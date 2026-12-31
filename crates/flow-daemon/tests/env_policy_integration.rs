#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The run environment at the daemon (ENVIRONMENT-04, ENVIRONMENT-06): the catalog overlay, the
//! project policy routes, the start preview, the start warning, and which CLI a key that bills
//! is held back from. Every daemon has its own data folder and an ephemeral port; only the last
//! two tests start CLIs, and those are fake scripts that write the NAMES they see.

mod support;

use std::{
    collections::{BTreeMap, BTreeSet},
    net::SocketAddr,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    BillingEnvVar, CliHarnessBackend, CliProviderDetector, EnvAuditSummary, EnvCatalogFile,
    EnvHeldBackReason, EnvStartPreview, HarnessDescriptor, HarnessDetection, HarnessEnvFacts,
    HarnessId, HarnessRegistry, LoginState, ProjectEnvPolicy, ProjectEnvironmentResponse, RunId,
    RunStatus, StartRunResponse, WorkspacePaths, session_runtime::InvocationDetailResponse,
};
use flow_daemon::{
    AppState, DaemonConfig, OriginPolicy, RunningDaemon, build_router, start_daemon_with_detector,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// Prefix of the variables the preview test sets in its child process, unique to this test.
const PROBE: &str = "PROMETHEON_ENV04_PROBE";

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let mut lines = self
            .0
            .lock()
            .map_err(|_| std::io::Error::other("poisoned"))?;
        lines.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Every log line of this test process so far (all its daemons, debug and above). The first
/// call installs the capture, so each test calls it before it starts a daemon.
fn logs() -> String {
    static LOGS: OnceLock<Capture> = OnceLock::new();
    let capture = LOGS.get_or_init(|| {
        let capture = Capture::default();
        let writer = capture.clone();
        let _ = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::DEBUG)
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .try_init();
        capture
    });
    let bytes = capture.0.lock().map_or_default(|b| b.clone());
    String::from_utf8_lossy(&bytes).into_owned()
}

async fn start(data_dir: &Path) -> TestResult<RunningDaemon> {
    let config = DaemonConfig {
        data_dir: data_dir.to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    Ok(support::start_daemon_without_clis(support::accepted(config)).await?)
}

async fn send(
    router: &Router,
    addr: SocketAddr,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, String)> {
    let builder = (Request::builder().method(method).uri(uri))
        .header(header::HOST, addr.to_string())
        .header(header::ORIGIN, format!("http://{addr}"));
    let req = match body {
        Some(value) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&value)?))?,
        None => builder.body(Body::empty())?,
    };
    let resp = router.clone().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 1 << 20).await?;
    Ok((status, String::from_utf8(bytes.to_vec())?))
}

async fn create_project(daemon: &RunningDaemon, root: &Path) -> TestResult<String> {
    std::fs::create_dir_all(root)?;
    let body = json!({ "name": "Env", "description": "", "root_path": root });
    let (status, answer) = send(
        &daemon.router(),
        daemon.addr(),
        Method::POST,
        "/api/projects",
        Some(body),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    let project: Value = serde_json::from_str(&answer)?;
    Ok(project["id"].as_str().ok_or("no project id")?.to_owned())
}

#[tokio::test]
async fn the_user_catalog_replaces_one_list_and_a_broken_one_is_skipped() -> TestResult {
    logs();
    let tmp = TempDir::new()?;
    let marker = "Q9broken_catalog_marker";
    let mut catalogs = Vec::new();
    for (name, user_file) in [
        ("over", r#"{"strict_names": ["PATH", "HOME"]}"#.to_owned()),
        ("broken", format!(r#"{{"secret_names": "{marker}"}}"#)),
    ] {
        let data = tmp.path().join(name).join("data");
        std::fs::create_dir_all(&data)?;
        std::fs::write(data.join("environment.json"), user_file)?;
        let daemon = start(&data).await?;
        let id = create_project(&daemon, &tmp.path().join(name).join("ws")).await?;
        let uri = format!("/api/projects/{id}/environment");
        let (status, body) = send(&daemon.router(), daemon.addr(), Method::GET, &uri, None).await?;
        daemon.shutdown().await;
        assert_eq!(status, StatusCode::OK, "{body}");
        catalogs.push(serde_json::from_str::<ProjectEnvironmentResponse>(&body)?.catalog);
    }
    let [over, broken] = catalogs.as_slice() else {
        return Err("expected two catalogs".into());
    };
    let shipped: EnvCatalogFile =
        serde_json::from_str(include_str!("../../../definitions/environment.json"))?;
    let patterns: Value =
        serde_json::from_str(include_str!("../../../definitions/secret-patterns.json"))?;
    let key_variables = patterns["key_variables"]
        .as_array()
        .ok_or("no key_variables")?;
    assert_eq!(over.strict_names, ["PATH", "HOME"]);
    assert_eq!(over.secret_name_patterns, shipped.secret_name_patterns);
    assert_eq!(over.not_secret_names, shipped.not_secret_names);
    assert!(over.secret_names.starts_with(&shipped.secret_names));
    for name in key_variables.iter().filter_map(Value::as_str) {
        assert!(
            over.secret_names.iter().any(|n| n == name),
            "{name} not added"
        );
    }
    // The broken file changed nothing: the shipped lists, the key variables added.
    let expected = EnvCatalogFile {
        strict_names: shipped.strict_names,
        ..over.clone()
    };
    assert_eq!(broken, &expected);
    let logs = logs();
    let broken_file = tmp.path().join("broken/data/environment.json");
    assert!(
        logs.contains(&format!("{}", broken_file.display())),
        "{logs}"
    );
    assert!(!logs.contains(marker), "the warning quoted the file");
    Ok(())
}

#[tokio::test]
async fn the_policy_round_trips_through_the_settings_file_and_bad_fields_answer_422() -> TestResult
{
    let tmp = TempDir::new()?;
    let daemon = start(&tmp.path().join("data")).await?;
    let (router, addr) = (daemon.router(), daemon.addr());
    let root = tmp.path().join("ws");
    let id = create_project(&daemon, &root).await?;
    let settings = WorkspacePaths::of(&root).settings_file;
    // A key of a newer version, which every write keeps.
    let mut file: Value = (std::fs::read_to_string(&settings).ok())
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_else(|| json!({}));
    file["future_key"] = json!({ "kept": true });
    std::fs::create_dir_all(settings.parent().ok_or("no .prometheon")?)?;
    std::fs::write(&settings, file.to_string())?;
    let untouched = std::fs::read(&settings)?;

    let uri = format!("/api/projects/{id}/environment");
    let (status, body) = send(&router, addr, Method::GET, &uri, None).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let read: ProjectEnvironmentResponse = serde_json::from_str(&body)?;
    assert_eq!(read.policy, ProjectEnvPolicy::default());
    let preview = format!("{uri}/preview");
    let (status, body) = send(&router, addr, Method::GET, &preview, None).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(std::fs::read(&settings)?, untouched, "a GET wrote");

    let policy = json!({
        "strict_mode": true,
        "pass": ["JAVA_HOME"],
        "hold_back": ["AWS_*"],
        "agents": { "agt_deploy": { "pass": ["AWS_PROFILE"] } },
        "check": { "pass": ["CI"] },
        "preview": { "hold_back": ["DATABASE_URL"] }
    });
    let (status, body) = send(&router, addr, Method::PUT, &uri, Some(policy.clone())).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let stored =
        || -> TestResult<Value> { Ok(serde_json::from_slice(&std::fs::read(&settings)?)?) };
    assert_eq!(stored()?["environment"], policy);
    assert_eq!(stored()?["future_key"], json!({ "kept": true }));
    let (_, body) = send(&router, addr, Method::GET, &uri, None).await?;
    let read: ProjectEnvironmentResponse = serde_json::from_str(&body)?;
    assert_eq!(serde_json::to_value(read.policy)?, policy);

    let key_shaped = format!("AKIA{}", "AB12".repeat(4));
    let cases = [
        (json!({ "pass": ["*"] }), "pass[0]", "*"),
        (
            json!({ "hold_back": ["DUPE_X", "dupe_x"] }),
            "hold_back[1]",
            "dupe_x",
        ),
        (
            json!({ "agents": { "agt_x": { "pass": ["1BAD_X"] } } }),
            "agents.agt_x.pass[0]",
            "1BAD_X",
        ),
        (
            json!({ "check": { "hold_back": ["BAD-X"] } }),
            "check.hold_back[0]",
            "BAD-X",
        ),
        (
            json!({ "preview": { "pass": ["OK", "BAD X"] } }),
            "preview.pass[1]",
            "BAD X",
        ),
        (
            json!({ "billing_opt_in": ["NOT_BILLING_X"] }),
            "billing_opt_in[0]",
            "NOT_BILLING_X",
        ),
        (
            json!({ "pass": [key_shaped] }),
            "pass[0]",
            key_shaped.as_str(),
        ),
        (json!({ "strict_mode": "maybe_x" }), "body", "maybe_x"),
    ];
    for (body, field, offending) in cases {
        let (status, answer) = send(&router, addr, Method::PUT, &uri, Some(body)).await?;
        let envelope: Value = serde_json::from_str(&answer)?;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{answer}");
        assert_eq!(envelope["fields"][0]["field"], field, "{answer}");
        // `*` is the one character the answer may hold: it explains the rule.
        let quoted = offending != "*" && answer.contains(offending);
        assert!(!quoted, "the 422 of {field} quoted its text");
    }
    assert_eq!(stored()?["environment"], policy, "a refused PUT wrote");
    daemon.shutdown().await;
    Ok(())
}

/// The daemon's registry with made-up environment facts for one harness and none for the
/// others.
struct WithFacts {
    inner: Arc<dyn HarnessRegistry>,
    id: HarnessId,
    facts: HarnessEnvFacts,
}

impl HarnessRegistry for WithFacts {
    fn get(&self, id: &HarnessId) -> Option<Arc<dyn CliHarnessBackend>> {
        self.inner.get(id)
    }
    fn all(&self) -> Vec<Arc<dyn CliHarnessBackend>> {
        self.inner.all()
    }
    fn descriptor(&self, id: &HarnessId) -> Option<HarnessDescriptor> {
        self.inner.descriptor(id)
    }
    fn env_facts(&self, id: &HarnessId) -> Option<HarnessEnvFacts> {
        (*id == self.id).then(|| self.facts.clone())
    }
}

/// Runs `test` again in a child process whose environment is known: a few names of this one,
/// the probe variables (each with a value made here) and `extra`; no value is ever printed.
fn run_in_child(test: &str, extra: &[(&str, &str)]) -> TestResult {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let value = format!("v{}x{nanos}", std::process::id());
    let mut child = Command::new(std::env::current_exe()?);
    child
        .args(["--exact", test, "--nocapture", "--test-threads=1"])
        .env_clear()
        .stdin(Stdio::null());
    for kept in [
        "PATH",
        "HOME",
        "TMPDIR",
        "FLOW_PLUGINS_DIR",
        "FLOW_DEFINITIONS_DIR",
    ] {
        if let Some(kept_value) = std::env::var_os(kept) {
            child.env(kept, kept_value);
        }
    }
    for suffix in ["TOKEN", "LOGIN", "BILLING"] {
        child.env(format!("{PROBE}_{suffix}"), &value);
    }
    child.env(
        format!("{PROBE}_URL"),
        format!("https://user:{value}@example.invalid/db"),
    );
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        child.env(
            format!("{PROBE}_RAW"),
            std::ffi::OsStr::from_bytes(b"\xff\xfe"),
        );
    }
    child.envs(extra.iter().copied());
    let out = child.output()?;
    let text = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
    let mut values = extra.iter().map(|(_, v)| *v).chain([value.as_str()]);
    assert!(!values.any(|v| text.contains(v)), "the output held a value");
    // A name that matches no test would pass with nothing run.
    let ran = out.status.success() && text.contains("test result: ok. 1 passed");
    assert!(ran, "{}", text.replace(&value, "<value>"));
    Ok(())
}

#[tokio::test]
async fn the_preview_answers_counts_and_names_and_no_value_reaches_a_body_or_a_log() -> TestResult {
    let Ok(value) = std::env::var(format!("{PROBE}_TOKEN")) else {
        return run_in_child(
            "the_preview_answers_counts_and_names_and_no_value_reaches_a_body_or_a_log",
            &[],
        );
    };
    logs();
    let tmp = TempDir::new()?;
    let daemon = start(&tmp.path().join("data")).await?;
    let id = create_project(&daemon, &tmp.path().join("ws")).await?;
    let inner = Arc::clone(&daemon.state().harness_registry);
    let harness = (inner.all().first().map(|h| h.harness_id())).ok_or("no harness")?;
    let (login, billing) = (format!("{PROBE}_LOGIN"), format!("{PROBE}_BILLING"));
    let facts = HarnessEnvFacts {
        login_env_names: vec![login.clone()],
        billing_env_vars: vec![BillingEnvVar {
            name: billing.clone(),
            effect: "Bills another account than the user's plan.".to_owned(),
        }],
        ..HarnessEnvFacts::default()
    };
    let registry = WithFacts {
        inner,
        id: harness.clone(),
        facts: facts.clone(),
    };
    let state = AppState {
        harness_registry: Arc::new(registry),
        ..daemon.state().clone()
    };
    let (addr, uri) = (daemon.addr(), format!("/api/projects/{id}/environment"));
    let router = build_router(state, None, OriginPolicy::new(addr, &[]));
    let mut bodies = Vec::new();
    let preview = format!("{uri}/preview?harnesses={harness}");
    let unreadable = u32::from(cfg!(unix));

    let (status, body) = send(&router, addr, Method::GET, &preview, None).await?;
    assert_eq!(status, StatusCode::OK);
    let before: EnvStartPreview = serde_json::from_str(&body)?;
    bodies.push(body);
    // The secret name, the address with a password, the billing variable.
    assert_eq!(before.held_back_count, 3 + unreadable);
    let read = |p: &EnvStartPreview| -> Vec<(HarnessId, String, EnvHeldBackReason)> {
        (p.cli_read.iter())
            .map(|r| (r.harness_id.clone(), r.name.clone(), r.reason))
            .collect()
    };
    let billing_held = (harness.clone(), billing.clone(), EnvHeldBackReason::Billing);
    assert_eq!(read(&before), [billing_held]);

    let ticked = json!({ "hold_back": [login], "billing_opt_in": [billing] });
    let (status, body) = send(&router, addr, Method::PUT, &uri, Some(ticked)).await?;
    assert_eq!(status, StatusCode::OK);
    let answer: ProjectEnvironmentResponse = serde_json::from_str(&body)?;
    assert_eq!(answer.harnesses.get(&harness), Some(&facts));
    bodies.push(body);
    let (status, body) = send(&router, addr, Method::GET, &preview, None).await?;
    assert_eq!(status, StatusCode::OK);
    let after: EnvStartPreview = serde_json::from_str(&body)?;
    bodies.push(body);
    // The billing variable now passes to its CLI; the login name is held by the project.
    assert_eq!(after.held_back_count, 3 + unreadable);
    let login_held = (harness, login, EnvHeldBackReason::ProjectRule);
    assert_eq!(read(&after), [login_held]);

    let unknown = format!("{uri}/preview?harnesses=NoSuchCli");
    let (status, body) = send(&router, addr, Method::GET, &unknown, None).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        serde_json::from_str::<Value>(&body)?["fields"][0]["field"],
        "harnesses[0]"
    );
    for uri in [uri.as_str(), "/api/health"] {
        bodies.push(send(&router, addr, Method::GET, uri, None).await?.1);
    }
    daemon.shutdown().await;
    assert!(
        bodies.iter().all(|b| !b.contains(&value)),
        "a body held a value"
    );
    assert!(!logs().contains(&value), "a log line held a value");
    Ok(())
}

#[tokio::test]
async fn health_warns_when_the_data_folder_is_inside_a_git_repository() -> TestResult {
    logs();
    let tmp = TempDir::new()?;
    std::fs::create_dir_all(tmp.path().join("repo/.git"))?;
    for (data, in_repo) in [
        (tmp.path().join("repo/data"), true),
        (tmp.path().join("plain/data"), false),
    ] {
        let daemon = start(&data).await?;
        let (router, addr) = (daemon.router(), daemon.addr());
        let (status, body) = send(&router, addr, Method::GET, "/api/health", None).await?;
        daemon.shutdown().await;
        assert_eq!(status, StatusCode::OK);
        let health: Value = serde_json::from_str(&body)?;
        if in_repo {
            let warning = &health["startup_warnings"][0];
            let folder = std::fs::canonicalize(&data)?.display().to_string();
            assert_eq!(health["status"], "ok");
            assert_eq!(warning["kind"], "data_dir_in_git_repo", "{body}");
            assert_eq!(warning["path"], folder.as_str());
            assert!(warning["message"].as_str().is_some_and(|m| !m.is_empty()));
        } else {
            // Unchanged for the callers that read it today.
            assert_eq!(health["status"], "ok");
            assert!(health.get("startup_warnings").is_none(), "{body}");
        }
    }
    assert!(logs().contains("the data folder lies inside a Git repository"));
    Ok(())
}

/// A key that Pi's shipped descriptor declares as changing who pays and Claude Code's does not.
const PI_KEY: &str = "OPENAI_API_KEY";
/// A key that looks like no secret, declared as changing who pays for Hermes by a user's file.
const PLAIN_KEY: &str = "ENV06_PLAIN_BILLING";
/// The sign-in variables of Pi and of Claude Code in their shipped descriptors.
const PI_LOGIN: &str = "ANTHROPIC_OAUTH_TOKEN";
const CLAUDE_LOGIN: &str = "CLAUDE_CODE_OAUTH_TOKEN";
/// The value of each of them in the test's child process: obviously no key, never printed.
const FAKE_VALUE: &str = "not-a-key-000";
const FAKE_ENV: [(&str, &str); 4] = [
    (PI_KEY, FAKE_VALUE),
    (PLAIN_KEY, FAKE_VALUE),
    (PI_LOGIN, FAKE_VALUE),
    (CLAUDE_LOGIN, FAKE_VALUE),
];
/// Appends one run's variable NAMES to the file next to the script (`$0.names`).
const RECORD: &str =
    "{ echo '---RUN---'; awk 'BEGIN { for (k in ENVIRON) print k }'; } >> \"$0.names\"";

/// Each harness in `.0` installed at its path, signed in.
struct At(Vec<(&'static str, PathBuf)>);

#[async_trait]
impl CliProviderDetector for At {
    async fn detect(&self) -> Vec<HarnessDetection> {
        (self.0.iter())
            .map(|(id, path)| HarnessDetection {
                harness_id: HarnessId::new(*id),
                installed: true,
                version: Some("1.0.0-fake".to_owned()),
                resolved_path: Some(path.clone()),
                login: LoginState::SignedIn,
                checked_versions: None,
                checked_version_notice: None,
            })
            .collect()
    }
}

/// A daemon over `tmp/data` holding the user's harness `files`, that finds each CLI of `clis`
/// (id, binary) at a fake script in `tmp/bin` which writes the NAMES it sees; and the scripts.
async fn fake_clis(
    tmp: &Path,
    clis: &[(&'static str, &str)],
    files: &[(&str, Value)],
) -> TestResult<(RunningDaemon, Vec<(&'static str, PathBuf)>)> {
    let (bin, data) = (tmp.join("bin"), tmp.join("data"));
    for dir in [&bin, &data.join("harnesses"), &tmp.join("ws")] {
        std::fs::create_dir_all(dir)?;
    }
    for (id, file) in files {
        let path = data.join("harnesses").join(format!("{id}.json"));
        std::fs::write(path, file.to_string())?;
    }
    let mut scripts = Vec::new();
    for (id, binary) in clis {
        let script = bin.join(binary);
        let body = format!("#!/usr/bin/env sh\ncat >/dev/null\n{RECORD}\n");
        std::fs::write(&script, body)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))?;
        }
        scripts.push((*id, script));
    }
    let config = DaemonConfig {
        data_dir: data,
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let detector = Arc::new(At(scripts.clone()));
    let daemon = start_daemon_with_detector(support::accepted(config), detector).await?;
    Ok((daemon, scripts))
}

/// The NAMES each run of `script` saw, one set per run.
fn names_of(script: &Path) -> Vec<BTreeSet<String>> {
    (std::fs::read_to_string(format!("{}.names", script.display())).unwrap_or_default())
        .split("---RUN---\n")
        .filter(|run| !run.trim().is_empty())
        .map(|run| run.lines().map(str::to_owned).collect())
        .collect()
}

/// Whether a file anywhere under `dir` holds `needle`.
fn any_file_holds(dir: &Path, needle: &[u8]) -> TestResult<bool> {
    for entry in std::fs::read_dir(dir)? {
        let (entry, kind) = entry.and_then(|e| Ok((e.path(), e.file_type()?)))?;
        let held = if kind.is_dir() {
            any_file_holds(&entry, needle)?
        } else {
            kind.is_file() && (std::fs::read(&entry)?.windows(needle.len())).any(|w| w == needle)
        };
        if held {
            return Ok(true);
        }
    }
    Ok(false)
}

fn held_for(audit: &EnvAuditSummary, name: &str) -> Option<EnvHeldBackReason> {
    (audit.held_back.iter())
        .find(|held| held.name == name)
        .map(|held| held.reason)
}

/// Every answer body of one daemon, to look for the value in at the end.
struct Calls<'a> {
    daemon: &'a RunningDaemon,
    bodies: Vec<String>,
}

impl Calls<'_> {
    async fn ok(&mut self, method: Method, uri: &str, body: Option<Value>) -> TestResult<Value> {
        let (router, addr) = (self.daemon.router(), self.daemon.addr());
        let (status, answer) = send(&router, addr, method, uri, body).await?;
        assert!(status.is_success(), "{uri}: {status} {answer}");
        let parsed = serde_json::from_str(&answer).unwrap_or(Value::Null);
        self.bodies.push(answer);
        Ok(parsed)
    }

    async fn project(&mut self, root: &Path) -> TestResult<String> {
        let body = json!({ "name": "Env", "description": "", "root_path": root });
        let project = self.ok(Method::POST, "/api/projects", Some(body)).await?;
        Ok(project["id"].as_str().ok_or("no project id")?.to_owned())
    }

    /// A global agent on `provider` whose own names are `env_names`.
    async fn agent(
        &mut self,
        provider: &str,
        model: &str,
        env_names: &[&str],
    ) -> TestResult<String> {
        let tools = json!({ "read": true, "edit": false, "shell": false, "web": false,
            "library_item_ids": [] });
        let ui_meta = json!({ "category": "Dev", "archived": false,
            "stop_on_repeat": false, "fallback_models": [], "fallback_when_judging": false,
            "quota_windows": [], "env_names": env_names });
        let body = json!({ "name": format!("Env {provider}"), "role": "Engineer",
            "runtime": { "runtime_kind": "cli_harness", "provider": provider, "model": model,
                "system_prompt": "", "main_prompt": "{{brief}}", "tools": tools },
            "output_contract": { "kind": "text", "expected_files": [] },
            "budgets": { "timeout_secs": 30 }, "ui_meta": ui_meta });
        let made = self.ok(Method::POST, "/api/agents", Some(body)).await?;
        Ok(made["id"].as_str().ok_or("no agent id")?.to_owned())
    }

    /// The audit of the first invocation of `run` once it has ended; `status` points at its
    /// status in the answer of `view`.
    async fn audit(
        &mut self,
        run: &RunId,
        view: &str,
        status: &str,
    ) -> TestResult<EnvAuditSummary> {
        let mut ended = false;
        for _ in 0..300 {
            let answer = self.ok(Method::GET, view, None).await?;
            let now = (answer.pointer(status).cloned()).map(serde_json::from_value::<RunStatus>);
            ended = matches!(
                now.transpose()?,
                Some(RunStatus::Succeeded | RunStatus::Failed | RunStatus::Cancelled)
            );
            if ended {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(ended, "the run did not end");
        let listed = (self.ok(Method::GET, &format!("/api/runs/{run}/invocations"), None)).await?;
        let id = listed[0]["id"].as_str().ok_or("no invocation")?.to_owned();
        let detail = self
            .ok(Method::GET, &format!("/api/invocations/{id}"), None)
            .await?;
        let detail: InvocationDetailResponse = serde_json::from_value(detail)?;
        Ok(detail.env_audit.ok_or("the invocation has no audit")?)
    }

    /// One trial of `agent` in `ws`, through the daemon: the audit of its invocation.
    async fn trial(&mut self, agent: &str, ws: &Path) -> TestResult<EnvAuditSummary> {
        let (uri, body) = (
            format!("/api/agents/{agent}/test"),
            json!({ "workspace_root": ws, "brief": "Look around" }),
        );
        let started: StartRunResponse =
            serde_json::from_value(self.ok(Method::POST, &uri, Some(body)).await?)?;
        let run = started.run_id;
        let view = format!("/api/trials/{run}");
        self.audit(&run, &view, "/run/summary/status").await
    }

    /// One run of the flow file `flow` in `project`: the audit of its first invocation.
    async fn flow_run(&mut self, project: &str, flow: &str) -> TestResult<EnvAuditSummary> {
        let uri = format!("/api/projects/{project}/flows/{flow}/runs");
        let body = json!({ "brief": "Look around", "spec_id": null });
        let started: StartRunResponse =
            serde_json::from_value(self.ok(Method::POST, &uri, Some(body)).await?)?;
        let run = started.run_id;
        let view = format!("/api/runs/{run}");
        self.audit(&run, &view, "/summary/status").await
    }
}

/// Asserts that neither one of `bodies`, a log line nor a file under `dir` held the fake value.
fn no_value_anywhere(bodies: &[String], dir: &Path) -> TestResult {
    let in_body = bodies.iter().any(|b| b.contains(FAKE_VALUE));
    assert!(!in_body, "a body held the value");
    assert!(!logs().contains(FAKE_VALUE), "a log line held the value");
    let stored = any_file_holds(dir, FAKE_VALUE.as_bytes())?;
    assert!(!stored, "a stored record or a file held the value");
    Ok(())
}

#[tokio::test]
async fn a_key_that_bills_is_held_from_each_cli_held_to_it_and_ordinary_for_another() -> TestResult
{
    if std::env::var(PI_KEY).ok().as_deref() != Some(FAKE_VALUE) {
        return run_in_child(
            "a_key_that_bills_is_held_from_each_cli_held_to_it_and_ordinary_for_another",
            &FAKE_ENV,
        );
    }
    logs();
    let tmp = TempDir::new()?;
    let ws = tmp.path().join("ws");
    // The user's own harness files: Hermes lists a key, OpenCode an empty list (it reads none).
    let effect = "Bills another account than your plan.";
    let plain = json!([{ "name": PLAIN_KEY, "effect": effect }]);
    let files = [
        (
            "Hermes",
            json!({ "harness_id": "Hermes", "billing_env_vars": plain }),
        ),
        (
            "OpenCode",
            json!({ "harness_id": "OpenCode", "billing_env_vars": [] }),
        ),
    ];
    let clis = [
        ("Pi", "pi"),
        ("ClaudeCode", "claude"),
        ("Codex", "codex"),
        ("OpenCode", "opencode"),
    ];
    let (daemon, scripts) = fake_clis(tmp.path(), &clis, &files).await?;
    let mut calls = Calls {
        daemon: &daemon,
        bodies: Vec::new(),
    };
    let id = calls.project(&ws).await?;
    let env_uri = format!("/api/projects/{id}/environment");
    let env = calls.ok(Method::GET, &env_uri, None).await?;
    let env: ProjectEnvironmentResponse = serde_json::from_value(env)?;
    let facts = |cli: &str| (env.harnesses.get(&HarnessId::new(cli)).cloned()).unwrap_or_default();
    let declares = |cli: &str, key: &str| facts(cli).billing_env_vars.iter().any(|v| v.name == key);
    let lists = declares("Pi", PI_KEY) && declares("Hermes", PLAIN_KEY);
    assert!(
        lists && !declares("ClaudeCode", PI_KEY),
        "the descriptors changed"
    );
    // Codex's file has no list at all; OpenCode's has an empty one.
    let undeclared = ["Codex", "OpenCode"].map(|cli| facts(cli).billing_undeclared);
    assert_eq!(undeclared, [true, false]);

    // One agent on each CLI, each naming both keys as its own.
    let mut agents = BTreeMap::new();
    let models = [
        "pi-model",
        "claude-sonnet-4-6",
        "gpt-5.4",
        "opencode-default",
    ];
    for ((provider, _), model) in clis.iter().zip(models) {
        let agent = calls.agent(provider, model, &[PI_KEY, PLAIN_KEY]).await?;
        agents.insert(*provider, agent);
    }

    let none = json!({});
    let ticked = json!({ "strict_mode": true, "billing_opt_in": [PI_KEY, PLAIN_KEY] });
    // (the project's rules, the CLI, the keys held back from it for billing, the ticked keys it
    // is given; both sorted by name)
    let cases: [(&Value, usize, &[&str], &[&str]); 8] = [
        // Pi holds its own key although its agent names it; the other key is ordinary to it.
        (&none, 0, &[PI_KEY], &[]),
        // Claude Code's list has neither: both are its agent's own names.
        (&none, 1, &[], &[]),
        // Codex has no list, so it is held to every declared key, the plain one too.
        (&none, 2, &[PLAIN_KEY, PI_KEY], &[]),
        // OpenCode's empty list says it reads none.
        (&none, 3, &[], &[]),
        // Ticked, in a strict project: each CLI held to a key gets it as a ticked one.
        (&ticked, 0, &[], &[PI_KEY]),
        (&ticked, 1, &[], &[]),
        (&ticked, 2, &[], &[PLAIN_KEY, PI_KEY]),
        (&ticked, 3, &[], &[]),
    ];
    for (rules, cli, held, ticked) in cases {
        calls.ok(Method::PUT, &env_uri, Some(rules.clone())).await?;
        let (provider, script) = &scripts[cli];
        let uri = format!("{env_uri}/preview?harnesses={provider}");
        let preview: EnvStartPreview =
            serde_json::from_value(calls.ok(Method::GET, &uri, None).await?)?;
        let before = names_of(script).len();
        let audit = calls.trial(&agents[provider], &ws).await?;
        let runs = names_of(script);
        assert!(runs.len() > before, "{provider} did not run");
        for name in [PI_KEY, PLAIN_KEY] {
            let sees = !held.contains(&name);
            for ran in &runs[before..] {
                assert_eq!(ran.contains(name), sees, "{provider} and {name}");
            }
            assert_eq!(
                audit.passed.iter().any(|n| n == name),
                sees,
                "{provider}: {name}"
            );
        }
        let billing = |reasons: Vec<(&str, EnvHeldBackReason)>| -> Vec<String> {
            (reasons.into_iter())
                .filter(|(_, reason)| *reason == EnvHeldBackReason::Billing)
                .map(|(name, _)| name.to_owned())
                .collect()
        };
        let at_start = billing(
            audit
                .held_back
                .iter()
                .map(|h| (h.name.as_str(), h.reason))
                .collect(),
        );
        assert_eq!(at_start, held, "why {provider} was not given them");
        // The start preview names the same keys as held back from it.
        let previewed = billing(
            preview
                .cli_read
                .iter()
                .map(|r| (r.name.as_str(), r.reason))
                .collect(),
        );
        assert_eq!(previewed, held, "the preview for {provider}");
        assert_eq!(audit.billing_passed, ticked, "{provider}");
    }

    let bodies = std::mem::take(&mut calls.bodies);
    daemon.shutdown().await;
    no_value_anywhere(&bodies, tmp.path())
}

#[tokio::test]
async fn a_flow_file_step_is_filtered_for_the_cli_that_runs_with_the_names_the_step_sets()
-> TestResult {
    if std::env::var(PI_KEY).ok().as_deref() != Some(FAKE_VALUE) {
        return run_in_child(
            "a_flow_file_step_is_filtered_for_the_cli_that_runs_with_the_names_the_step_sets",
            &FAKE_ENV,
        );
    }
    logs();
    let tmp = TempDir::new()?;
    let clis = [("Pi", "pi"), ("ClaudeCode", "claude")];
    let (daemon, scripts) = fake_clis(tmp.path(), &clis, &[]).await?;
    let mut calls = Calls {
        daemon: &daemon,
        bodies: Vec::new(),
    };
    let id = calls.project(&tmp.path().join("ws")).await?;
    // A Claude Code agent that names nothing, in a flow file whose step moves it to Pi and
    // names Pi's key and a plain one. The step's CLI runs, filtered as Pi: its sign-in name and
    // the step's plain name reach it, Claude Code's sign-in name does not, and Pi's own key is
    // held back from it although the step names it.
    let agent = calls.agent("ClaudeCode", "claude-sonnet-4-6", &[]).await?;
    let mut flow: Value = serde_json::from_str(include_str!(
        "../../../definitions/flows/flw_single_agent.json"
    ))?;
    flow["flow_id"] = json!("flw_env06_step");
    flow["is_template"] = json!(false);
    flow["agents"][0]["agent_id"] = json!(agent);
    flow["agents"][0]["overrides"] = json!({ "provider": "Pi", "env_names": [PI_KEY, PLAIN_KEY] });
    calls
        .ok(Method::POST, "/api/flows/import", Some(flow))
        .await?;
    let slots = json!({ "slot_assignments": { "worker": agent } });
    let binding = format!("/api/projects/{id}/flows/flw_env06_step");
    calls.ok(Method::PUT, &binding, Some(slots)).await?;

    let audit = calls.flow_run(&id, "flw_env06_step").await?;
    let (pi, claude) = (names_of(&scripts[0].1), names_of(&scripts[1].1));
    assert!(
        !pi.is_empty() && claude.is_empty(),
        "another CLI than the step's ran"
    );
    for ran in &pi {
        assert!(
            ran.contains(PI_LOGIN) && !ran.contains(CLAUDE_LOGIN),
            "the sign-in names"
        );
        assert!(ran.contains(PLAIN_KEY), "the step's own name");
        assert!(!ran.contains(PI_KEY), "Pi's own key");
    }
    assert!(audit.passed.iter().any(|n| n == PLAIN_KEY));
    let secret = Some(EnvHeldBackReason::SecretName);
    assert_eq!(held_for(&audit, CLAUDE_LOGIN), secret);
    assert_eq!(held_for(&audit, PI_KEY), Some(EnvHeldBackReason::Billing));
    assert!(audit.billing_passed.is_empty());

    let bodies = std::mem::take(&mut calls.bodies);
    daemon.shutdown().await;
    no_value_anywhere(&bodies, tmp.path())
}
