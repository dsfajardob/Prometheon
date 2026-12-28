#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! The plugin host API (Line C, C4; `docs/PLUGINS.md` §7): `POST /api/plugin-host` with the
//! ticket of one call, run batches confirmed by the user against the preflight's hash and run as
//! trial runs marked with their plugin, follow-up runs held to their reservation, the host
//! listener told with a ticket of its own, proposals settled only by the user with an undo that
//! never throws away a later edit, an open batch holding the plugin against an uninstall, the
//! user's cancel working while the plugin is off, a batch left open by a stopped daemon ended
//! `app_stopped`, and an open action taking a form's values within its bounds and its scope.
//!
//! Fake CLIs only: the `claude` here is a shell script, the plugin a Node fixture.

mod support;

use std::{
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
    AgentId, CliProviderDetector, HarnessDetection, HarnessId, LoginState, PluginId,
    PluginRunBatchId, PluginRunRef,
};
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon_with_detector};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const ID: &str = "host-api-probe";

struct Fake(PathBuf);

#[async_trait]
impl CliProviderDetector for Fake {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("ClaudeCode"),
            installed: true,
            version: Some("2.1.0-fake".to_owned()),
            resolved_path: Some(self.0.clone()),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

struct App {
    d: RunningDaemon,
    tmp: PathBuf,
    ws: PathBuf,
    project: String,
    worker: String,
    judge: String,
}

fn git(dir: &Path, args: &[&str]) -> TestResult {
    let mut cmd = std::process::Command::new("git");
    let sandbox = support::test_git_config().ok_or("git config")?;
    cmd.env("GIT_CONFIG_GLOBAL", sandbox)
        .env("GIT_CONFIG_NOSYSTEM", "1");
    let out = cmd.arg("-C").arg(dir).args(args).output()?;
    assert!(out.status.success(), "git {args:?}");
    Ok(())
}

/// A fake `claude` that logs each prompt to `prompts.log`, reports 100 + 20 tokens and answers
/// "Reply to <its prompt on one line>"; a prompt holding `SLOW` sleeps first.
fn fake_claude(tmp: &Path) -> TestResult<PathBuf> {
    let (bin, log) = (tmp.join("claude"), tmp.join("prompts.log"));
    let script = format!(
        "#!/bin/sh\nin=$(cat)\nprintf '%s\\n---\\n' \"$in\" >> '{l}'\n\
         case \"$in\" in *SLOW*) sleep 30;; esac\n\
         echo '{{\"type\":\"usage\",\"usage\":{{\"input_tokens\":100,\"output_tokens\":20}}}}'\n\
         printf '%s' \"$in\" | node -e 'let s=require(\"fs\").readFileSync(0,\"utf8\");\
         process.stdout.write(JSON.stringify({{type:\"result\",subtype:\"success\",\
         result:\"Reply to \"+s.replace(/\\s+/g,\" \").trim()}})+\"\\n\")'\n",
        l = log.display(),
    );
    std::fs::write(&bin, script)?;
    std::fs::set_permissions(&bin, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    Ok(bin)
}

fn config(tmp: &Path) -> DaemonConfig {
    DaemonConfig {
        data_dir: tmp.join("data"),
        port: 0,
        plugin_clone_dir: tmp.join("clones"),
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    }
}

impl App {
    /// A daemon with the fake `claude`, a Git project, the probe plugin installed and on for the
    /// project (no grant given yet), and two agents: a worker and a judge.
    async fn boot(tmp: &Path) -> TestResult<Self> {
        let bin = fake_claude(tmp)?;
        let ws = tmp.join("ws");
        std::fs::create_dir_all(&ws)?;
        std::fs::write(ws.join("README.md"), "# mine\n")?;
        git(&ws, &["init", "-q"])?;
        git(&ws, &["add", "."])?;
        let commit = [
            "-c",
            "user.name=u",
            "-c",
            "user.email=u@x",
            "commit",
            "-qm",
            "i",
        ];
        git(&ws, &commit)?;
        let ws = std::fs::canonicalize(ws)?;
        let config = support::accepted(config(tmp));
        let d = start_daemon_with_detector(config, Arc::new(Fake(bin))).await?;
        let mut app = Self {
            d,
            tmp: tmp.to_path_buf(),
            ws: ws.clone(),
            project: String::new(),
            worker: String::new(),
            judge: String::new(),
        };
        let body = json!({ "name": "Mine", "description": "", "root_path": ws });
        let (status, project) = app.api(Method::POST, "/api/projects", Some(body)).await?;
        assert_eq!(status, StatusCode::CREATED, "{project}");
        app.project = project["id"].as_str().unwrap_or_default().to_owned();
        app.install().await?;
        app.worker = app
            .agent("Worker", "claude-sonnet-4-6", "Do it: {{brief}}")
            .await?;
        app.judge = app
            .agent("Judge", "claude-haiku-4-5", "Judge: {{brief}}")
            .await?;
        Ok(app)
    }

    async fn install(&self) -> TestResult {
        let src = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/plugins/host-api-probe");
        let source = json!({ "kind": "local_folder", "path": std::fs::canonicalize(src)? });
        let (_, shown) = self
            .api(Method::POST, "/api/plugins/preview", Some(source.clone()))
            .await?;
        let req = json!({ "source": source, "approved_review_hash": shown["review_hash"],
                          "expected_pin": shown["pin"],
                          "confirmed_notice_hash": shown["notice"]["notice_hash"] });
        let (status, body) = self
            .api(Method::POST, "/api/plugins/install", Some(req))
            .await?;
        assert!(status.is_success(), "{status} {body}");
        self.enable(true).await
    }

    async fn enable(&self, on: bool) -> TestResult {
        let body = json!({ "scope": { "kind": "project", "workspace": self.ws }, "enabled": on });
        let uri = format!("/api/plugins/{ID}/enablement");
        let (status, body) = self.api(Method::PUT, &uri, Some(body)).await?;
        assert!(status.is_success(), "{status} {body}");
        Ok(())
    }

    async fn grant(&self, grants: &[&str]) -> TestResult {
        let grants: Vec<Value> = (grants.iter())
            .map(|g| json!({ "grant": g, "allowed": true }))
            .collect();
        let body = json!({ "scope": { "kind": "app" }, "grants": grants });
        let uri = format!("/api/plugins/{ID}/grants");
        let (status, body) = self.api(Method::PUT, &uri, Some(body)).await?;
        assert!(status.is_success(), "{status} {body}");
        Ok(())
    }

    async fn agent(&self, name: &str, model: &str, main: &str) -> TestResult<String> {
        let tools = json!({"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []});
        let agent = json!({"name": name, "role": "Engineer", "output_contract": {"kind": "any"},
            "runtime": {"runtime_kind": "cli_harness", "provider": "ClaudeCode", "model": model,
                "system_prompt": "Be careful.", "main_prompt": main, "tools": tools},
            "budgets": {"timeout_secs": 60}});
        let (status, body) = self.api(Method::POST, "/api/agents", Some(agent)).await?;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        Ok(body["id"].as_str().unwrap_or_default().to_owned())
    }

    async fn send(
        &self,
        m: Method,
        uri: &str,
        body: Option<Value>,
        bearer: Option<&str>,
        origin: bool,
    ) -> TestResult<(StatusCode, Value)> {
        let mut req = Request::builder()
            .method(m)
            .uri(uri)
            .header(header::HOST, self.d.addr().to_string())
            .header(header::CONTENT_TYPE, "application/json");
        if origin {
            req = req.header(header::ORIGIN, self.d.origin());
        }
        if let Some(ticket) = bearer {
            req = req.header(header::AUTHORIZATION, format!("Bearer {ticket}"));
        }
        let body = body.map_or_else(Body::empty, |b| Body::from(b.to_string()));
        let resp = self.d.router().oneshot(req.body(body)?).await?;
        let status = resp.status();
        let bytes = to_bytes(resp.into_body(), 8 << 20).await?;
        Ok((
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        ))
    }

    async fn api(
        &self,
        m: Method,
        uri: &str,
        body: Option<Value>,
    ) -> TestResult<(StatusCode, Value)> {
        self.send(m, uri, body, None, true).await
    }

    /// Runs action `id` with `arguments` (and `scope`); the action's HTTP answer.
    async fn action(
        &self,
        id: &str,
        arguments: Value,
        scope: Option<Value>,
    ) -> TestResult<(StatusCode, Value)> {
        let mut body = json!({ "project_id": self.project, "arguments": arguments });
        if let Some(scope) = scope {
            body["scope"] = scope;
        }
        let uri = format!("/api/plugins/{ID}/actions/{id}");
        self.api(Method::POST, &uri, Some(body)).await
    }

    /// One host call made by the plugin from an action: the host's answer as the plugin read it.
    async fn host(&self, method: &str, params: Value) -> TestResult<Value> {
        let call = json!({ "call": { "method": method, "params": params } });
        let (status, body) = self.action("host", call, None).await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        let found = find(&body, "has_ticket").ok_or_else(|| format!("no answer: {body}"))?;
        assert_eq!(found["has_ticket"], true, "{found}");
        Ok(found["answer"].clone())
    }

    fn data_dir(&self) -> PathBuf {
        self.ws.join(".prometheon").join("plugins").join(ID)
    }

    fn lines(&self, file: &str) -> Vec<Value> {
        let raw = std::fs::read_to_string(self.data_dir().join(file)).unwrap_or_default();
        raw.lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }

    fn batch_uri(&self, batch: &str, tail: &str) -> String {
        format!("/api/plugins/{ID}/run-batches/{batch}{tail}")
    }

    async fn batch(&self, batch: &str) -> TestResult<Value> {
        let uri = format!("{}?project_id={}", self.batch_uri(batch, ""), self.project);
        let (status, body) = self.api(Method::GET, &uri, None).await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        Ok(body)
    }

    /// Waits for the batch to end (60 s at most); the batch as it ended.
    async fn ended(&self, batch: &str) -> TestResult<Value> {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let b = self.batch(batch).await?;
            if b["ended_at_utc_ms"].is_i64() {
                return Ok(b);
            }
            if Instant::now() >= deadline {
                return Err(format!("the batch did not end: {b}").into());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Waits until the listener recorded `count` events of kind `event` (30 s at most).
    async fn heard(&self, event: &str, count: usize) -> TestResult<Vec<Value>> {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let events = self.lines("events.jsonl");
            if events.iter().filter(|e| e["event"] == event).count() >= count {
                return Ok(events);
            }
            if Instant::now() >= deadline {
                return Err(format!("no {event} event: {events:?}").into());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// One of the user's batch routes (`confirm`, `decline`, `cancel`), `extra` in the body.
    async fn user(&self, batch: &str, what: &str, extra: Value) -> TestResult<(StatusCode, Value)> {
        let mut body = json!({ "project_id": self.project });
        if let (Some(b), Some(e)) = (body.as_object_mut(), extra.as_object()) {
            b.extend(e.clone());
        }
        let uri = self.batch_uri(batch, &format!("/{what}"));
        self.api(Method::POST, &uri, Some(body)).await
    }

    /// Confirms `batch` with the hash it was shown with.
    async fn confirm(&self, batch: &Value) -> TestResult<(StatusCode, Value)> {
        let id = batch["batch_id"].as_str().unwrap_or_default();
        let hash = batch["preflight"]["preflight_hash"].clone();
        self.user(id, "confirm", json!({ "confirmed_preflight_hash": hash }))
            .await
    }

    /// How many batch rows the project's store holds.
    async fn batch_rows(&self) -> TestResult<i64> {
        let store = self.d.state().workspaces.open(&self.ws).await?;
        let n = sqlx::query_scalar("SELECT COUNT(*) FROM plugin_run_batches")
            .fetch_one(store.db().pool())
            .await?;
        Ok(n)
    }

    async fn agent_prompt(&self, id: &str) -> TestResult<Value> {
        let (_, agent) = self
            .api(Method::GET, &format!("/api/agents/{id}"), None)
            .await?;
        Ok(agent)
    }
}

/// The first object of `v` holding `key`, looking inside JSON texts too.
fn find(v: &Value, key: &str) -> Option<Value> {
    match v {
        Value::Object(o) if o.contains_key(key) => Some(v.clone()),
        Value::Object(o) => o.values().find_map(|v| find(v, key)),
        Value::Array(a) => a.iter().find_map(|v| find(v, key)),
        Value::String(s) => serde_json::from_str::<Value>(s)
            .ok()
            .filter(|p| p.is_object() || p.is_array())
            .and_then(|p| find(&p, key)),
        Value::Null | Value::Bool(_) | Value::Number(_) => None,
    }
}

fn refused(answer: &Value) -> &str {
    (answer["answer"] == "refused")
        .then(|| answer["value"]["code"].as_str())
        .flatten()
        .unwrap_or("")
}

/// The refusal of a user's route: `plugin_refusal: { code: "host", refusal: { code } }`.
fn host_refusal(body: &Value) -> &str {
    body.pointer("/plugin_refusal/refusal/code")
        .and_then(Value::as_str)
        .unwrap_or("")
}

fn run(key: &str, agent: &str, text: &str) -> Value {
    json!({ "key": key, "agent_id": agent, "input": [{ "kind": "text", "text": text }] })
}

fn id_of(batch: &Value) -> String {
    batch["batch_id"].as_str().unwrap_or_default().to_owned()
}

/// The batch life end to end: grants checked, a record without `records.read` refused, nothing
/// before the user's confirm with the current hash, the runs one after the other as trial runs
/// marked with their plugin, follow-ups held to their reservation (another agent or model
/// refused, none of the call added), the listener told with its own ticket, and no ticket
/// written anywhere.
#[tokio::test]
async fn a_batch_runs_after_the_confirm_and_follow_ups_hold_to_their_reservation() -> TestResult {
    let tmp = TempDir::new()?;
    let a = App::boot(tmp.path()).await?;
    let request = json!({
        "title": "Compare", "group": "exp_1",
        "runs": [run("a", &a.worker, "Case A"), run("b", &a.worker, "Case B")],
        "follow_ups": [{ "agent_id": a.judge, "model": "claude-haiku-4-5", "tools": "none", "runs": 1 }],
        "limits": { "max_runs": 5 }
    });

    // No grant yet: refused, typed.
    let answer = a.host("runs.request", request.clone()).await?;
    assert_eq!(
        (refused(&answer), answer["value"]["grant"].as_str()),
        ("grant_missing", Some("runs.start")),
        "{answer}"
    );
    a.grant(&["runs.start"]).await?;
    // A run that names a record needs records.read too, and the whole call is refused.
    let mut reading = request.clone();
    reading["runs"][1]["input"] =
        json!([{ "kind": "recorded_invocation", "invocation_id": "inv_x" }]);
    let answer = a.host("runs.request", reading).await?;
    assert_eq!(
        (refused(&answer), answer["value"]["grant"].as_str()),
        ("grant_missing", Some("records.read")),
        "{answer}"
    );
    // A reservation that reads records needs records.read at the request too.
    let mut reserving_records = request.clone();
    reserving_records["follow_ups"][0]["reads_records"] = json!(true);
    let answer = a.host("runs.request", reserving_records).await?;
    assert_eq!(
        (refused(&answer), answer["value"]["grant"].as_str()),
        ("grant_missing", Some("records.read")),
        "{answer}"
    );
    assert_eq!(a.host("runs.list", json!({})).await?["value"], json!([]));

    let answer = a.host("runs.request", request.clone()).await?;
    assert_eq!(answer["answer"], "batch", "{answer}");
    let batch = answer["value"].clone();
    let id = id_of(&batch);
    assert_eq!(batch["state"], "awaiting_confirmation");
    let preflight = &batch["preflight"];
    assert_eq!(
        (
            preflight["runs"].as_u64(),
            preflight["follow_up_runs"].as_u64()
        ),
        (Some(2), Some(1)),
        "{batch}"
    );
    // The worker keeps its edit and shell tools; the judge's reserved run keeps none.
    assert_eq!(preflight["runs_with_write_tools"], 2);
    let hash = preflight["preflight_hash"].clone();
    // One open batch per plugin and project.
    let again = a.host("runs.request", request.clone()).await?;
    assert_eq!(
        (refused(&again), again["value"]["batch_id"].as_str()),
        ("batch_open", Some(id.as_str()))
    );
    // Every ticket ended with its action.
    assert_eq!(a.d.state().plugin_host.live_tickets(), 0);
    // The door without a ticket, or with one that is not live (no Origin: a plugin sends none).
    let call = json!({ "method": "runs.list", "params": {} });
    let door = "/api/plugin-host";
    let (status, body) = a
        .send(Method::POST, door, Some(call.clone()), None, false)
        .await?;
    assert_eq!(
        (status, refused(&body)),
        (StatusCode::UNAUTHORIZED, "ticket_refused")
    );
    let (_, body) = a
        .send(Method::POST, door, Some(call), Some("pht_0000"), false)
        .await?;
    assert_eq!(refused(&body), "ticket_refused");

    // What the listener does after run b: a judge run of another model, a call adding the
    // reserved judge run with a worker run, a judge run reading a record when the reservation
    // counted none (even with records.read granted), and one carrying plugin changes are all not
    // reserved (and nothing of any of them is added); a new batch cannot be asked for from an
    // event; the reserved judge run alone is added.
    a.grant(&["runs.start", "records.read"]).await?;
    let judge = |model: &str| {
        json!({ "key": "judge", "agent_id": a.judge, "model": model, "tools": "none",
                "input": [{ "kind": "run_output", "key": "a" }, { "kind": "run_output", "key": "b" }] })
    };
    let judge_reading = json!({ "key": "jr", "agent_id": a.judge, "model": "claude-haiku-4-5",
        "tools": "none", "input": [{ "kind": "recorded_invocation", "invocation_id": "inv_x" }] });
    let judge_plugins = json!({ "key": "jp", "agent_id": a.judge, "model": "claude-haiku-4-5",
        "tools": "none", "plugins": { "other": { "enabled": false } },
        "input": [{ "kind": "run_output", "key": "a" }] });
    let worker =
        json!({ "key": "w", "agent_id": a.worker, "input": [{ "kind": "text", "text": "x" }] });
    let add =
        |runs: Value| json!({ "method": "runs.add", "params": { "batch_id": id, "runs": runs } });
    let plan = json!({ "run_ended": { "b": [
        add(json!([judge("claude-opus-4-6")])),
        add(json!([judge("claude-haiku-4-5"), worker])),
        add(json!([judge_reading])),
        add(json!([judge_plugins])),
        { "method": "runs.request", "params": request },
        add(json!([judge("claude-haiku-4-5")])),
    ] } });
    std::fs::write(a.data_dir().join("plan.json"), plan.to_string())?;

    // Nothing has started: a confirm with stale figures is refused with the current hash.
    let stale = json!({ "confirmed_preflight_hash": "0".repeat(64) });
    let (status, body) = a.user(&id, "confirm", stale).await?;
    assert_eq!(
        (status, host_refusal(&body)),
        (StatusCode::CONFLICT, "preflight_changed"),
        "{body}"
    );
    assert_eq!(body["plugin_refusal"]["refusal"]["preflight_hash"], hash);
    assert!(!a.tmp.join("prompts.log").exists());
    let (status, body) = a.confirm(&batch).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], "running");

    let ended = a.ended(&id).await?;
    assert_eq!(ended["state"], "finished", "{ended}");
    let states: Vec<(&str, &str)> = (ended["runs"].as_array().into_iter().flatten())
        .map(|r| {
            (
                r["key"].as_str().unwrap_or(""),
                r["state"].as_str().unwrap_or(""),
            )
        })
        .collect();
    assert_eq!(
        states,
        [
            ("a", "succeeded"),
            ("b", "succeeded"),
            ("judge", "succeeded")
        ]
    );
    assert_eq!(ended["starts"], 3);
    assert!(
        ended
            .get("follow_ups_left")
            .and_then(Value::as_array)
            .is_none_or(Vec::is_empty),
        "{ended}"
    );
    assert_eq!(ended["spent_tokens"]["input_tokens"], 300);
    let calls = a.lines("calls.jsonl");
    let codes: Vec<&str> = (calls.iter())
        .map(|c| match c["answer"]["answer"].as_str() {
            Some("refused") => c["answer"]["value"]["code"].as_str().unwrap_or(""),
            Some(other) => other,
            None => "",
        })
        .collect();
    assert_eq!(
        codes,
        [
            "not_reserved",
            "not_reserved",
            "not_reserved",
            "not_reserved",
            "wrong_caller",
            "batch"
        ],
        "{calls:?}"
    );
    assert_eq!(calls[1]["answer"]["value"]["key"], "w");
    assert_eq!(calls[2]["answer"]["value"]["key"], "jr");
    assert_eq!(calls[3]["answer"]["value"]["key"], "jp");
    // The judge read both outputs.
    let prompts = std::fs::read_to_string(a.tmp.join("prompts.log"))?;
    let judged = (prompts.split("\n---\n"))
        .find(|p| p.contains("Judge:"))
        .unwrap_or("");
    assert!(
        judged.contains("Reply to Do it: Case A") && judged.contains("Reply to Do it: Case B"),
        "{prompts}"
    );

    // The listener heard each step, each time with a ticket, as a host event.
    let events = a.heard("batch_ended", 1).await?;
    let heard: Vec<&str> = events.iter().filter_map(|e| e["event"].as_str()).collect();
    assert_eq!(
        heard,
        [
            "batch_confirmed",
            "run_ended",
            "run_ended",
            "run_ended",
            "batch_ended"
        ],
        "{events:?}"
    );
    assert!(
        (events.iter()).all(|e| e["has_ticket"] == true && e["kind"] == "host_event"),
        "{events:?}"
    );
    assert_eq!(events[1]["output"], "Reply to Do it: Case A");

    // Each run is a trial run of the project marked with its plugin, batch and key.
    let store = a.d.state().workspaces.open(&a.ws).await?;
    let worker_id = AgentId::new(a.worker.as_str());
    let trials = store.db().list_agent_trial_runs(&worker_id).await?;
    let mut marks: Vec<Option<PluginRunRef>> = trials.into_iter().map(|t| t.plugin).collect();
    marks.sort_by_key(|m| m.as_ref().map(|m| m.key.clone()));
    let mark = |key: &str| {
        Some(PluginRunRef {
            plugin_id: PluginId::new(ID),
            batch_id: PluginRunBatchId::new(id.as_str()),
            key: key.to_owned(),
        })
    };
    assert_eq!(marks, [mark("a"), mark("b")]);
    drop(store);
    // The output, read back by the plugin and through the user's route.
    let output = a
        .host("runs.output", json!({ "batch_id": id, "key": "b" }))
        .await?;
    assert_eq!(
        output["value"]["text"], "Reply to Do it: Case B",
        "{output}"
    );
    let uri = format!(
        "{}?project_id={}&key=a",
        a.batch_uri(&id, "/output"),
        a.project
    );
    let (status, body) = a.api(Method::GET, &uri, None).await?;
    assert_eq!(
        (
            status,
            body["text"].as_str(),
            body["truncated"].as_bool().unwrap_or(false)
        ),
        (StatusCode::OK, Some("Reply to Do it: Case A"), false),
        "{body}"
    );
    let listed = a.host("runs.list", json!({ "group": "exp_1" })).await?;
    assert_eq!(listed["value"][0]["batch_id"], json!(id));
    let uri = format!("/api/plugin-run-batches?project_id={}", a.project);
    let (_, every) = a.api(Method::GET, &uri, None).await?;
    assert_eq!(every["batches"][0]["plugin_id"], ID);

    // No ticket in the project's records or the plugin's action log.
    for file in ["store.db", "store.db-wal"] {
        let bytes = std::fs::read(a.ws.join(".prometheon").join(file)).unwrap_or_default();
        assert!(!bytes.windows(4).any(|w| w == b"pht_"), "{file}");
    }
    let log = std::fs::read_to_string(a.data_dir().join("actions.log.jsonl"))?;
    assert!(!log.contains("pht_"));
    a.d.shutdown().await;
    Ok(())
}

/// Limits: a batch whose estimate passes one is shown so and refused at the confirm; a token
/// limit reached during the batch stops it at once, the run left skipped with that reason.
/// Emergency Stop ends a running batch.
#[tokio::test]
async fn a_batch_stops_at_its_first_limit_and_on_emergency_stop() -> TestResult {
    let tmp = TempDir::new()?;
    let a = App::boot(tmp.path()).await?;
    a.grant(&["runs.start"]).await?;
    let runs =
        |keys: &[&str]| -> Vec<Value> { keys.iter().map(|k| run(k, &a.worker, k)).collect() };
    let three =
        json!({ "title": "Three", "runs": runs(&["a", "b", "c"]), "limits": { "max_runs": 2 } });
    let batch = a.host("runs.request", three).await?["value"].clone();
    assert_eq!(
        batch["preflight"]["exceeded_limits"],
        json!(["runs"]),
        "{batch}"
    );
    let (status, body) = a.confirm(&batch).await?;
    assert_eq!(
        (status, host_refusal(&body)),
        (StatusCode::UNPROCESSABLE_ENTITY, "over_limits")
    );
    let (status, body) = a.user(&id_of(&batch), "decline", json!({})).await?;
    assert_eq!(
        (status, body["state"].as_str()),
        (StatusCode::OK, Some("declined"))
    );

    // Estimated under 100 tokens, but each run spends 120: the batch stops after the first.
    let two = json!({ "title": "Two", "runs": runs(&["a", "b"]),
        "limits": { "max_runs": 2, "max_tokens": 100 } });
    let batch = a.host("runs.request", two).await?["value"].clone();
    assert_eq!(batch["preflight"]["exceeded_limits"], json!([]), "{batch}");
    assert_eq!(a.confirm(&batch).await?.0, StatusCode::OK);
    let ended = a.ended(&id_of(&batch)).await?;
    let tokens = json!({ "kind": "limit", "limit": "tokens" });
    assert_eq!(
        (&ended["state"], &ended["reason"]),
        (&json!("stopped"), &tokens),
        "{ended}"
    );
    assert_eq!(ended["runs"][0]["state"], "succeeded");
    assert_eq!(
        (&ended["runs"][1]["state"], &ended["runs"][1]["reason"]),
        (&json!("skipped"), &tokens)
    );
    assert_eq!(ended["starts"], 1);

    // Emergency Stop ends a running batch; its run is cut and the next one skipped.
    let slow =
        json!({ "title": "Slow", "runs": runs(&["SLOW", "t"]), "limits": { "max_runs": 2 } });
    let batch = a.host("runs.request", slow).await?["value"].clone();
    let id = id_of(&batch);
    assert_eq!(a.confirm(&batch).await?.0, StatusCode::OK);
    let deadline = Instant::now() + Duration::from_secs(20);
    while a.batch(&id).await?["runs"][0]["state"] != "running" && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let (status, _) = a.api(Method::POST, "/api/emergency-stop", None).await?;
    assert_eq!(status, StatusCode::OK);
    let ended = a.ended(&id).await?;
    assert_eq!(
        (ended["state"].as_str(), ended["reason"]["kind"].as_str()),
        (Some("stopped"), Some("user_stopped")),
        "{ended}"
    );
    assert_eq!(ended["runs"][1]["state"], "skipped");
    a.d.shutdown().await;
    Ok(())
}

/// Proposals: settings read with the grant only, a proposal resting on a stale value refused, an
/// acceptance by the user written as a new version of the agent's history, and an undo refused
/// `target_changed` once the user edited the setting by hand, the edit intact.
#[tokio::test]
async fn an_accepted_proposal_writes_a_version_and_its_undo_keeps_a_later_edit() -> TestResult {
    let tmp = TempDir::new()?;
    let a = App::boot(tmp.path()).await?;
    let query = json!({ "agent_ids": [a.worker], "prompts_only": true });
    let answer = a.host("definitions.settings", query.clone()).await?;
    assert_eq!(
        (refused(&answer), answer["value"]["grant"].as_str()),
        ("grant_missing", Some("definitions.propose"))
    );
    a.grant(&["definitions.propose"]).await?;
    let settings = a.host("definitions.settings", query).await?;
    let system = (settings["value"].as_array().into_iter().flatten())
        .find(|s| s["target"]["kind"] == "agent_system_prompt")
        .cloned()
        .unwrap_or(Value::Null);
    assert_eq!(
        (system["value"].as_str(), system["definition_name"].as_str()),
        (Some("Be careful."), Some("Worker")),
        "{settings}"
    );
    let target = json!({ "kind": "agent_system_prompt", "agent_id": a.worker });
    let propose = |value: &str, extra: Value| {
        let mut p = json!({ "target": target, "proposed": value, "reason": "Fewer slips." });
        if let (Some(p), Some(e)) = (p.as_object_mut(), extra.as_object()) {
            p.extend(e.clone());
        }
        p
    };

    let stale = propose("Be bold.", json!({ "expected_before": "Something else." }));
    let answer = a.host("definitions.propose", stale).await?;
    assert_eq!(refused(&answer), "target_changed", "{answer}");
    let p1 = propose(
        "Be very careful.",
        json!({ "group": "exp_1", "expected_before": "Be careful." }),
    );
    let p1 = a.host("definitions.propose", p1).await?["value"].clone();
    assert_eq!(
        (p1["status"].as_str(), p1["before"].as_str()),
        (Some("pending"), Some("Be careful.")),
        "{p1}"
    );
    assert!(
        p1["diff"]
            .as_str()
            .is_some_and(|d| d.contains("+Be very careful.")),
        "{p1}"
    );
    assert_eq!(p1["app_wide"], true);
    let p1_id = p1["proposal_id"].as_str().unwrap_or_default().to_owned();

    // Only the user accepts: a new version of the agent, with the proposal as its origin.
    let uri = |id: &str, what: &str| format!("/api/plugins/{ID}/proposals/{id}/{what}");
    let versions = format!("/api/agents/{}/versions", a.worker);
    let (_, before) = a.api(Method::GET, &versions, None).await?;
    let body = json!({ "project_id": a.project });
    let (status, accepted) = a
        .api(Method::POST, &uri(&p1_id, "accept"), Some(body.clone()))
        .await?;
    assert_eq!(status, StatusCode::OK, "{accepted}");
    assert_eq!(
        (
            accepted["proposal"]["status"].as_str(),
            accepted["proposal"]["applied"].as_str()
        ),
        (Some("accepted"), Some("Be very careful."))
    );
    let agent = a.agent_prompt(&a.worker).await?;
    assert_eq!(agent["runtime"]["system_prompt"], "Be very careful.");
    let (_, after) = a.api(Method::GET, &versions, None).await?;
    let len = |v: &Value| v.as_array().map_or(0, Vec::len);
    assert_eq!(len(&after), len(&before) + 1, "{after}");
    assert!(after.to_string().contains(&p1_id), "{after}");
    let events = a.heard("proposal_settled", 1).await?;
    assert!(
        (events.iter()).any(|e| e["state"] == "accepted" && e["has_ticket"] == true),
        "{events:?}"
    );

    // The user edits the prompt by hand: the undo is refused and the edit stays.
    let mut edited = agent.clone();
    edited["runtime"]["system_prompt"] = json!("Hand edited.");
    let put = format!("/api/agents/{}", a.worker);
    let (status, edit) = a.api(Method::PUT, &put, Some(edited)).await?;
    assert!(status.is_success(), "{status} {edit}");
    let (status, refusal) = a
        .api(Method::POST, &uri(&p1_id, "undo"), Some(body.clone()))
        .await?;
    assert_eq!(
        (status, host_refusal(&refusal)),
        (StatusCode::CONFLICT, "target_changed"),
        "{refusal}"
    );
    let agent = a.agent_prompt(&a.worker).await?;
    assert_eq!(agent["runtime"]["system_prompt"], "Hand edited.");

    // A refused proposal cannot be undone; an accepted one whose change is in place can.
    let p2 = a
        .host("definitions.propose", propose("Be quick.", json!({})))
        .await?;
    let p2 = p2["value"]["proposal_id"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let (status, _) = a
        .api(Method::POST, &uri(&p2, "refuse"), Some(body.clone()))
        .await?;
    assert_eq!(status, StatusCode::OK);
    let (status, refusal) = a
        .api(Method::POST, &uri(&p2, "undo"), Some(body.clone()))
        .await?;
    assert_eq!(
        (status, host_refusal(&refusal)),
        (StatusCode::CONFLICT, "proposal_state")
    );
    let p3 = a
        .host("definitions.propose", propose("Be calm.", json!({})))
        .await?;
    let p3 = p3["value"]["proposal_id"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let edit = json!({ "project_id": a.project, "edited_value": "Be calm, always." });
    let (status, accepted) = a.api(Method::POST, &uri(&p3, "accept"), Some(edit)).await?;
    assert_eq!(
        (status, accepted["proposal"]["status"].as_str()),
        (StatusCode::OK, Some("accepted_after_edit")),
        "{accepted}"
    );
    let (status, undone) = a
        .api(Method::POST, &uri(&p3, "undo"), Some(body.clone()))
        .await?;
    assert_eq!(
        (status, undone["proposal"]["status"].as_str()),
        (StatusCode::OK, Some("undone")),
        "{undone}"
    );
    let agent = a.agent_prompt(&a.worker).await?;
    assert_eq!(agent["runtime"]["system_prompt"], "Hand edited.");
    let listed = a
        .host("definitions.proposals", json!({ "group": "exp_1" }))
        .await?;
    assert_eq!(
        listed["value"].as_array().map(Vec::len),
        Some(1),
        "{listed}"
    );
    let uri = format!(
        "/api/plugins/{ID}/proposals?project_id={}&status=undone",
        a.project
    );
    let (_, listed) = a.api(Method::GET, &uri, None).await?;
    assert_eq!(listed["proposals"][0]["proposal"]["proposal_id"], json!(p3));
    assert!(listed["proposals"][0]["impact"].is_object(), "{listed}");
    a.d.shutdown().await;
    Ok(())
}

/// An open batch holds its plugin: no uninstall. The user's cancel works also while the plugin
/// is off. Uninstalling keeps the host's rows, with the plugin's data or without. A batch a
/// stopped daemon left open is ended `app_stopped` at the next start.
#[tokio::test]
async fn an_open_batch_blocks_uninstall_and_the_users_cancel_works_while_the_plugin_is_off()
-> TestResult {
    let tmp = TempDir::new()?;
    let a = App::boot(tmp.path()).await?;
    a.grant(&["runs.start"]).await?;
    let one =
        json!({ "title": "One", "runs": [run("a", &a.worker, "1")], "limits": { "max_runs": 1 } });
    let id = id_of(&a.host("runs.request", one.clone()).await?["value"]);
    let plugin = format!("/api/plugins/{ID}");
    let (status, body) = a.api(Method::DELETE, &plugin, None).await?;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    a.enable(false).await?;
    let (status, body) = a.user(&id, "cancel", json!({})).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        (body["state"].as_str(), body["reason"]["kind"].as_str()),
        (Some("stopped"), Some("user_stopped"))
    );
    let (status, body) = a.api(Method::DELETE, &plugin, None).await?;
    assert!(status.is_success(), "{status} {body}");
    assert_eq!(a.batch_rows().await?, 1);

    // Installed again: a batch left waiting when the daemon stops ends app_stopped at the next
    // start, and an uninstall that deletes the plugin's data keeps the host's rows.
    a.install().await?;
    a.grant(&["runs.start"]).await?;
    let id = id_of(&a.host("runs.request", one).await?["value"]);
    let App {
        d,
        tmp: path,
        ws,
        project,
        ..
    } = a;
    d.shutdown().await;
    let config = support::accepted(config(&path));
    let d = start_daemon_with_detector(config, Arc::new(Fake(path.join("claude")))).await?;
    let b = App {
        d,
        tmp: path,
        ws,
        project,
        worker: String::new(),
        judge: String::new(),
    };
    let left = b.batch(&id).await?;
    assert_eq!(
        (left["state"].as_str(), left["reason"]["kind"].as_str()),
        (Some("stopped"), Some("app_stopped")),
        "{left}"
    );
    assert_eq!(left["runs"][0]["state"], "skipped");
    let (status, body) = b
        .api(Method::DELETE, &format!("{plugin}?delete_data=true"), None)
        .await?;
    assert!(status.is_success(), "{status} {body}");
    assert!(!b.data_dir().exists());
    assert_eq!(b.batch_rows().await?, 2);
    b.d.shutdown().await;
    Ok(())
}

/// An action with open arguments takes a form's values (a list, a multi-select, a definition
/// setting) within 256 KiB and the secret scan, its declared arguments still checked; the
/// request's scope reaches the server as its `PROMETHEON_*_ID` variables once it is held to the
/// project.
#[tokio::test]
async fn an_open_action_takes_form_values_within_its_bounds_and_its_scope() -> TestResult {
    let tmp = TempDir::new()?;
    let a = App::boot(tmp.path()).await?;
    let form = json!({
        "title": "Variant 1",
        "criteria": [{ "label": "Clear", "weight": 1, "must_pass": true }],
        "picks": ["written", "recorded"],
        "setting": { "kind": "agent_system_prompt", "agent_id": a.worker },
    });
    let scope = json!({ "agent_id": a.worker });
    let (status, body) = a.action("form", form.clone(), Some(scope)).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let echoed = find(&body, "scope").ok_or_else(|| format!("{body}"))?;
    assert_eq!(echoed["arguments"], form);
    assert_eq!(echoed["scope"]["agent_id"], json!(a.worker));
    assert_eq!(echoed["scope"]["invocation_kind"], "action");
    // A plugin that asks for a host grant holds a ticket in an action.
    assert_eq!(echoed["has_ticket"], true);

    // A declared argument is still checked against its field.
    let (status, body) = a.action("form", json!({ "title": 5 }), None).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["plugin_refusal"]["field"], "arguments.title");
    // A credential anywhere is refused, the field named and the value never echoed.
    let secret = format!("ghp_{}", "a1".repeat(18));
    let (status, body) = a
        .action("form", json!({ "criteria": [{ "label": secret }] }), None)
        .await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body["plugin_refusal"]["field"],
        "arguments.criteria[0].label"
    );
    assert!(!body.to_string().contains(&secret));
    // At most 256 KiB.
    let big = json!({ "notes": "x".repeat(300 * 1024) });
    let (status, body) = a.action("form", big, None).await?;
    assert_eq!(
        (status, body["plugin_refusal"]["field"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("arguments"))
    );
    // A scope that is not of this project is refused before the plugin starts.
    for (scope, field) in [
        (json!({ "session_id": "ses_missing" }), "scope.session_id"),
        (json!({ "turn_id": "turn_1" }), "scope.turn_id"),
        (json!({ "run_id": "run_missing" }), "scope.run_id"),
        (json!({ "agent_id": "agt_missing" }), "scope.agent_id"),
    ] {
        let (status, body) = a.action("form", json!({}), Some(scope)).await?;
        assert_eq!(
            (status, body["plugin_refusal"]["field"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some(field)),
            "{body}"
        );
    }
    a.d.shutdown().await;
    Ok(())
}
