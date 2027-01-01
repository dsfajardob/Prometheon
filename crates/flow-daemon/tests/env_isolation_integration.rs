#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Every process the daemon starts for a run or a check inherits only what the run environment
//! filter passes (ENVIRONMENT-04B), one test per kind of process: agent runs, a check command, a
//! Builder turn, a limit-hold probe, code nodes and their test runs, custom programs. Each test
//! runs again in a child process whose environment it knows; the fake CLIs and scripts write the
//! NAMES of the variables they see, never a value, and no value may reach a stored audit, a
//! route body, a log line or the child's output.

mod support;

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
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
    AgentConfigFile, AgentId, AgentInvocation, AgentOverride, AgentToolName, AssetStore,
    BillingEnvVar, CliHarnessBackend, CliProviderDetector, CodeLanguage, CodeNodeTestRunRequest,
    CodeNodeTestRunResponse, ComposedPromptBundle, ConversationMode, EdgeKind, EffectivePlugin,
    EffortId, EnvAuditSummary, EnvHeldBackReason, EnvScope, FlowEdge, FlowGraph, FlowId, FlowNode,
    FlowNodeUiMeta, HarnessCommandLine, HarnessDescriptor, HarnessDetection, HarnessEnvFacts,
    HarnessId, HarnessRegistry, HarnessStreamEvent, LibrarySourceId, LoginState,
    NodeExecutionRequest, NodeExecutor, NodeId, NodeKind, NodePosition, OutputKind, PluginId,
    PluginRunKind, PortId, RunEvent, RunEventSink, RunId, RunStatus, SessionId, StartRunResponse,
    StepId, StreamSource, ToolEndpoint, ToolGrantSet, TrialRunView, TurnId, WorkspacePaths,
    default_ports_for_kind, ports,
    session_runtime::{InvocationDetailResponse, InvocationKind, InvocationPlan},
};
use flow_daemon::{
    AgentToolService, CodeExecutor, DaemonConfig, HarnessDetectionCache, InvocationRequest,
    InvocationRunner, RunningDaemon, WorkspaceStores,
    code_executor::CodePluginTools,
    env_policy::StartupEnvironment,
    limit_holds::{AdapterProbe, LimitProbe, ProbeResult},
    plugin_context::SavedPluginLayers,
    run_manager::RunLaunch,
    start_daemon_with_detector,
};
use flow_engine::{executors::LeaseTrackingWorktreeDriver, library_inject::RunPlugin};
use flow_git_cas::{FsAssetStore, GitWorktreeDriver};
use flow_harnesses::HeadlessHarnessAdapter;
use serde_json::{Value, json};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// Prefix of the variables the child process is given, unique to this file.
const PROBE: &str = "ENV04B_PROBE";
/// A variable of the user's that starts like the daemon's own `FLOW_*` names.
const USER_FLOW: &str = "FLOW_ENV04B_USER";
/// A `UV_*` variable (one of a custom program's basics) that looks like a secret.
const UV_SECRET: &str = "UV_ENV04B_PUBLISH_TOKEN";
/// Appends one run's variable NAMES to the file next to the script (`$0.names`).
const RECORD: &str =
    "{ echo '---RUN---'; awk 'BEGIN { for (k in ENVIRON) print k }'; } >> \"$0.names\"";

fn probe(suffix: &str) -> String {
    format!("{PROBE}_{suffix}")
}

/// Appends one run's variable NAMES to `file`.
fn record_to(file: &Path) -> String {
    let file = file.display().to_string().replace('\'', "'\\''");
    format!("{{ echo '---RUN---'; awk 'BEGIN {{ for (k in ENVIRON) print k }}'; }} >> '{file}'")
}

/// The names each run recorded in `file`, one set per run.
fn runs(file: &Path) -> Vec<BTreeSet<String>> {
    (std::fs::read_to_string(file).unwrap_or_default())
        .split("---RUN---\n")
        .filter(|run| !run.trim().is_empty())
        .map(|run| run.lines().map(str::to_owned).collect())
        .collect()
}

fn names_of(script: &Path) -> Vec<BTreeSet<String>> {
    runs(&PathBuf::from(format!("{}.names", script.display())))
}

/// Asserts by name only: a message never holds a value.
fn assert_sees(names: &BTreeSet<String>, seen: &[&str], unseen: &[&str], what: &str) {
    for name in seen {
        assert!(names.contains(*name), "{what} did not see {name}");
    }
    for name in unseen {
        assert!(!names.contains(*name), "{what} saw {name}");
    }
}

fn held_for(audit: &EnvAuditSummary, name: &str) -> Option<EnvHeldBackReason> {
    (audit.held_back.iter())
        .find(|held| held.name == name)
        .map(|held| held.reason)
}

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

/// Every log line of this test process so far. The first call installs the capture.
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

/// Runs `test` again in a child process with a known environment: a few names of this one, the
/// probe variables (a value made here and never printed) and `extra`.
fn run_in_child(test: &str, extra: &[(&str, &OsStr)]) -> TestResult {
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
    for suffix in ["TOKEN", "PLAIN", "BILLING", "BILLING_TOKEN"] {
        child.env(probe(suffix), &value);
    }
    child.env(USER_FLOW, &value);
    child.env(
        probe("URL"),
        format!("https://user:{value}@example.invalid/db"),
    );
    for (name, extra_value) in extra {
        child.env(name, extra_value);
    }
    let out = child.output()?;
    let text = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
    assert!(!text.contains(&value), "the child's output held a value");
    // A name that matches no test would pass with nothing run.
    let ran = out.status.success() && text.contains("test result: ok. 1 passed");
    assert!(ran, "{}", text.replace(&value, "<value>"));
    Ok(())
}

fn write_exec(path: &Path, body: &str) -> TestResult {
    std::fs::write(path, body)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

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

async fn start(data_dir: &Path, clis: At) -> TestResult<RunningDaemon> {
    let config = DaemonConfig {
        data_dir: data_dir.to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    Ok(start_daemon_with_detector(support::accepted(config), Arc::new(clis)).await?)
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
    let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
    Ok((status, String::from_utf8(bytes.to_vec())?))
}

/// Every answer body of one daemon, to look for a value in at the end.
struct Client<'a> {
    daemon: &'a RunningDaemon,
    bodies: Vec<String>,
}

impl Client<'_> {
    async fn call(&mut self, method: Method, uri: &str, body: Option<Value>) -> TestResult<Value> {
        let (router, addr) = (self.daemon.router(), self.daemon.addr());
        let (status, answer) = send(&router, addr, method, uri, body).await?;
        assert!(status.is_success(), "{uri}: {status} {answer}");
        let parsed = serde_json::from_str(&answer).unwrap_or(Value::Null);
        self.bodies.push(answer);
        Ok(parsed)
    }

    async fn create_project(&mut self, root: &Path) -> TestResult<String> {
        std::fs::create_dir_all(root)?;
        let body = json!({ "name": "Env", "description": "", "root_path": root });
        let project = self.call(Method::POST, "/api/projects", Some(body)).await?;
        Ok(project["id"].as_str().ok_or("no project id")?.to_owned())
    }

    async fn trial(&mut self, agent: &str, ws: &Path) -> TestResult<RunId> {
        let uri = format!("/api/agents/{agent}/test");
        let body = json!({ "workspace_root": ws, "brief": "Look around" });
        let started: StartRunResponse =
            serde_json::from_value(self.call(Method::POST, &uri, Some(body)).await?)?;
        for _ in 0..300 {
            let uri = format!("/api/trials/{}", started.run_id);
            let view: TrialRunView =
                serde_json::from_value(self.call(Method::GET, &uri, None).await?)?;
            if matches!(
                view.run.summary.status,
                RunStatus::Succeeded | RunStatus::Failed | RunStatus::Cancelled
            ) {
                return Ok(started.run_id);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Err("the trial did not end".into())
    }

    /// The environment audit of the run's one invocation, read through its route.
    async fn audit(&mut self, run: &RunId) -> TestResult<(String, Option<EnvAuditSummary>)> {
        let listed = self
            .call(Method::GET, &format!("/api/runs/{run}/invocations"), None)
            .await?;
        let id = listed[0]["id"].as_str().ok_or("no invocation")?.to_owned();
        let uri = format!("/api/invocations/{id}");
        let detail: InvocationDetailResponse =
            serde_json::from_value(self.call(Method::GET, &uri, None).await?)?;
        Ok((id, detail.env_audit))
    }
}

/// Every stored audit of the workspace, read the way the store keeps it.
async fn stored_audits(ws: &Path) -> TestResult<Vec<Option<String>>> {
    let options = SqliteConnectOptions::new()
        .filename(WorkspacePaths::of(ws).store_db)
        .read_only(true);
    let pool = SqlitePoolOptions::new().connect_with(options).await?;
    let rows: Vec<Option<String>> =
        sqlx::query_scalar("SELECT env_audit_json FROM invocations ORDER BY rowid")
            .fetch_all(&pool)
            .await?;
    pool.close().await;
    Ok(rows)
}

fn the_value() -> TestResult<String> {
    Ok(std::env::var(probe("TOKEN"))?)
}

#[tokio::test]
async fn an_agent_run_inherits_what_its_project_rules_pass_read_at_each_start() -> TestResult {
    if std::env::var_os(probe("TOKEN")).is_none() {
        return run_in_child(
            "an_agent_run_inherits_what_its_project_rules_pass_read_at_each_start",
            &[],
        );
    }
    let value = the_value()?;
    logs();
    let tmp = TempDir::new()?;
    let (bin, ws) = (tmp.path().join("bin"), tmp.path().join("ws"));
    std::fs::create_dir_all(&bin)?;
    let fixture = std::fs::canonicalize(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-cli-provider.mjs"),
    )?;
    let claude = bin.join("claude");
    let fx = fixture.display();
    let script =
        format!("#!/usr/bin/env sh\n{RECORD}\nexec node '{fx}' --provider claude \"$@\"\n");
    write_exec(&claude, &script)?;
    let daemon = start(
        &tmp.path().join("data"),
        At(vec![("ClaudeCode", claude.clone())]),
    )
    .await?;
    let mut client = Client {
        daemon: &daemon,
        bodies: Vec::new(),
    };
    let project = client.create_project(&ws).await?;
    let env_uri = format!("/api/projects/{project}/environment");
    let (plain, token, url) = (probe("PLAIN"), probe("TOKEN"), probe("URL"));
    // The daemon sets its own FLOW_* names, the scratch folder and the tool wiring after the
    // inherited set: a project rule naming them holds back only the user's.
    let rules = json!({ "hold_back": [plain, "FLOW_*", "TMPDIR", "PROMETHEON_*"] });
    client.call(Method::PUT, &env_uri, Some(rules)).await?;
    let agent = client
        .call(
            Method::POST,
            "/api/agents",
            Some(json!({
                "name": "Env Agent", "role": "Engineer",
                "runtime": { "runtime_kind": "cli_harness", "provider": "ClaudeCode",
                    "model": "claude-sonnet-4-6", "system_prompt": "", "main_prompt": "{{brief}}",
                    "tools": { "read": true, "edit": false, "shell": false, "web": false,
                        "library_item_ids": [] } },
                "output_contract": { "kind": "text", "expected_files": [] },
                "budgets": { "timeout_secs": 30 }
            })),
        )
        .await?;
    let agent = agent["id"].as_str().ok_or("no agent id")?.to_owned();

    let first = client.trial(&agent, &ws).await?;
    let seen = names_of(&claude);
    assert!(!seen.is_empty(), "the CLI did not run");
    let own = ["FLOW_RUN_ID", "FLOW_NODE_ID", "TMPDIR"];
    for ran in &seen {
        let unseen = [token.as_str(), &url, &plain, USER_FLOW];
        assert_sees(ran, &["PATH", "HOME"], &unseen, "run 1");
        assert_sees(ran, &own, &[], "run 1");
    }
    let (id, audit) = client.audit(&first).await?;
    let audit = audit.ok_or("run 1 has no audit")?;
    assert_eq!(audit.scope, EnvScope::Agent);
    assert!(audit.passed.iter().any(|n| n == "PATH"));
    let reasons = [
        (&token, EnvHeldBackReason::SecretName),
        (&url, EnvHeldBackReason::PasswordUrl),
        (&plain, EnvHeldBackReason::ProjectRule),
    ];
    for (name, reason) in reasons {
        assert_eq!(held_for(&audit, name), Some(reason), "{name}");
    }
    assert_eq!(
        held_for(&audit, USER_FLOW),
        Some(EnvHeldBackReason::ProjectRule)
    );

    // The rules are read again when the next run starts.
    client.call(Method::PUT, &env_uri, Some(json!({}))).await?;
    let before = seen.len();
    let second = client.trial(&agent, &ws).await?;
    let seen = names_of(&claude);
    assert!(seen.len() > before, "the CLI did not run again");
    for ran in &seen[before..] {
        let unseen = [token.as_str(), &url];
        assert_sees(ran, &[plain.as_str(), USER_FLOW, "PATH"], &unseen, "run 2");
    }
    let (_, audit) = client.audit(&second).await?;
    assert!(audit.ok_or("run 2 has no audit")?.passed.contains(&plain));

    let stored = stored_audits(&ws).await?;
    assert_eq!(
        stored.iter().flatten().count(),
        2,
        "an audit was not stored"
    );
    assert!(stored.iter().flatten().all(|raw| !raw.contains(&value)));

    // A store without the column (not upgraded yet) answers no audit.
    let options = SqliteConnectOptions::new()
        .filename(WorkspacePaths::of(&ws).store_db)
        .journal_mode(SqliteJournalMode::Wal);
    let pool = SqlitePoolOptions::new().connect_with(options).await?;
    sqlx::query("ALTER TABLE invocations DROP COLUMN env_audit_json")
        .execute(&pool)
        .await?;
    pool.close().await;
    let uri = format!("/api/invocations/{id}");
    let detail: InvocationDetailResponse =
        serde_json::from_value(client.call(Method::GET, &uri, None).await?)?;
    assert_eq!((detail.id.as_str(), detail.env_audit), (id.as_str(), None));

    let bodies = std::mem::take(&mut client.bodies);
    daemon.shutdown().await;
    assert!(
        bodies.iter().all(|b| !b.contains(&value)),
        "a body held a value"
    );
    assert!(!logs().contains(&value), "a log line held a value");
    Ok(())
}

#[tokio::test]
async fn names_the_project_a_node_and_a_wired_mcp_server_keep_reach_only_their_runs() -> TestResult
{
    let kept =
        ["PROJECT", "AGENT", "NODE", "MCP", "ALL"].map(|by| probe(&format!("KEPT_{by}_TOKEN")));
    if std::env::var_os(probe("TOKEN")).is_none() {
        let extra: Vec<(&str, &OsStr)> = (kept.iter())
            .map(|name| (name.as_str(), OsStr::new("kept")))
            .collect();
        return run_in_child(
            "names_the_project_a_node_and_a_wired_mcp_server_keep_reach_only_their_runs",
            &extra,
        );
    }
    let [by_project, by_agent, by_node, by_server, by_all] = kept.each_ref().map(String::as_str);
    let tmp = TempDir::new()?;
    let (bin, ws) = (tmp.path().join("bin"), tmp.path().join("ws"));
    std::fs::create_dir_all(&bin)?;
    std::fs::create_dir_all(&ws)?;
    let ws = std::fs::canonicalize(ws)?;
    let fixture = std::fs::canonicalize(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-cli-provider.mjs"),
    )?;
    // Each node's runs record their names in `claude.<node>.names`.
    let claude = bin.join("claude");
    let record = "{ echo '---RUN---'; awk 'BEGIN { for (k in ENVIRON) print k }'; } >> \"$0.$FLOW_NODE_ID.names\"";
    let fx = fixture.display();
    let script =
        format!("#!/usr/bin/env sh\n{record}\nexec node '{fx}' --provider claude \"$@\"\n");
    write_exec(&claude, &script)?;
    let clis = At(vec![("ClaudeCode", claude.clone())]);
    let daemon = start(&tmp.path().join("data"), clis).await?;
    let mut client = Client {
        daemon: &daemon,
        bodies: Vec::new(),
    };
    client.create_project(&ws).await?;
    let server = json!([{ "id": "mcp_env", "name": "mcp_env", "command": "node",
        "args": ["server.mjs"], "env_names": [by_server], "enabled": true }]);
    (client.call(Method::PUT, "/api/library/local-mcp", Some(server))).await?;
    let mut agents = Vec::new();
    for (name, items) in [("Env Wired", json!(["mcp_env"])), ("Env Plain", json!([]))] {
        let tools = json!({ "read": true, "edit": false, "shell": false, "web": false,
            "library_item_ids": items });
        let body = json!({ "name": name, "role": "Engineer",
            "runtime": { "runtime_kind": "cli_harness", "provider": "ClaudeCode",
                "model": "claude-sonnet-4-6", "system_prompt": "", "main_prompt": "Do it.",
                "tools": tools },
            "output_contract": { "kind": "any" }, "budgets": { "timeout_secs": 30 } });
        let made = client.call(Method::POST, "/api/agents", Some(body)).await?;
        agents.push(made["id"].as_str().ok_or("no agent id")?.to_owned());
    }
    let [wired, plain] = <[String; 2]>::try_from(agents).map_err(|_| "two agents")?;
    // Every agent of the project keeps one name; an override entry replaces an agent's own
    // names, and the wired agent's entry wins over the one for all agents.
    let settings = WorkspacePaths::of(&ws).settings_file;
    std::fs::create_dir_all(settings.parent().ok_or("no .prometheon")?)?;
    let layers = json!({ "env_names": [by_project], "agent_overrides": [
        { "agent_id": "__all__", "changes": { "env_names": [by_all] } },
        { "agent_id": wired, "changes": { "env_names": [by_agent] } }] });
    std::fs::write(&settings, layers.to_string())?;

    let node = |id: &str, kind: NodeKind| {
        let (inputs, outputs) = default_ports_for_kind(&kind);
        let (position, ui_meta) = (NodePosition::default(), None);
        let (id, label) = (NodeId::from(id), id.to_owned());
        FlowNode {
            id,
            label,
            kind,
            position,
            inputs,
            outputs,
            ui_meta,
        }
    };
    let agent_node = |id: &str, agent: &str, overrides: Option<AgentOverride>| {
        let agent_id = Some(AgentId::new(agent));
        let required_output = Some(OutputKind::Text);
        let output_globs = Vec::new();
        let kind = NodeKind::Agent {
            agent_id,
            overrides,
            output_globs,
            required_output,
        };
        node(id, kind)
    };
    let by_node_layer = AgentOverride {
        env_names: Some(vec![by_node.to_owned()]),
        ..AgentOverride::default()
    };
    let nodes = vec![
        node("start", NodeKind::Start {}),
        agent_node("n_wired", &wired, Some(by_node_layer)),
        agent_node("n_plain", &plain, None),
    ];
    let edges = ["n_wired", "n_plain"].map(|id| FlowEdge {
        id: format!("e_{id}"),
        source_node: NodeId::from("start"),
        source_port: PortId::from(ports::START_OUT),
        target_node: NodeId::from(id),
        target_port: PortId::from(ports::HARNESS_IN_PROMPT),
        kind: EdgeKind::Forward,
        interaction: None,
        when: None,
        is_default: None,
        fan_out: None,
        handoff_mode: None,
    });
    let (id, name) = (FlowId::from("flw_env_kept"), "Kept".to_owned());
    let flow = FlowGraph {
        id,
        name,
        description: String::new(),
        nodes,
        edges: edges.to_vec(),
        ui_meta: None,
    };
    let workspace_root = Some(ws.clone());
    let launch = RunLaunch::Graph {
        flow: Box::new(flow),
        workspace_root,
        session: None,
    };
    let started = (daemon.state().run_manager.start_run(launch).await)
        .map_err(|e| format!("start_run: {e:?}"))?;
    let uri = format!("/api/runs/{}", started.run_id);
    let mut status = String::new();
    for _ in 0..600 {
        let run = client.call(Method::GET, &uri, None).await?;
        let now = run.pointer("/summary/status").and_then(Value::as_str);
        status = now.unwrap_or_default().to_owned();
        if !matches!(status.as_str(), "Queued" | "Running") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(status, "Succeeded");

    let names = |node: &str| runs(&PathBuf::from(format!("{}.{node}.names", claude.display())));
    let (on_wired, on_plain) = (names("n_wired"), names("n_plain"));
    assert!(
        !on_wired.is_empty() && !on_plain.is_empty(),
        "a CLI did not run"
    );
    let token = probe("TOKEN");
    for ran in &on_wired {
        let seen = [by_project, by_agent, by_server];
        assert_sees(
            ran,
            &seen,
            &[by_node, by_all, token.as_str()],
            "the wired node",
        );
    }
    for ran in &on_plain {
        let unseen = [by_agent, by_node, by_server, token.as_str()];
        assert_sees(ran, &[by_project, by_all], &unseen, "the plain node");
    }
    // The audit lists the kept names as passed.
    let audits: Vec<EnvAuditSummary> = (stored_audits(&ws).await?.into_iter().flatten())
        .map(|raw| serde_json::from_str(&raw))
        .collect::<Result<_, _>>()?;
    assert_eq!(audits.len(), 2);
    let passed = |name: &str| {
        let has = |audit: &&EnvAuditSummary| audit.passed.iter().any(|p| p == name);
        audits.iter().filter(has).count()
    };
    let counts = [by_project, by_server, by_all, by_node].map(passed);
    assert_eq!(counts, [2, 1, 1, 0]);
    daemon.shutdown().await;
    Ok(())
}

/// A CLI whose runs only record what they see.
struct EnvCli(&'static str);

impl CliHarnessBackend for EnvCli {
    fn harness_id(&self) -> HarnessId {
        HarnessId::new(self.0)
    }
    fn class_name(&self) -> &'static str {
        "FakeHarness"
    }
    fn display_name(&self) -> &'static str {
        self.0
    }
    fn binary_name(&self) -> &'static str {
        self.0
    }
    fn capabilities(&self) -> Vec<String> {
        Vec::new()
    }
    fn build_agent_invocation_args(
        &self,
        _: &str,
        _: Option<EffortId>,
        _: &str,
        _: &str,
        _: &[String],
    ) -> Vec<String> {
        Vec::new()
    }
    fn build_invocation(&self, _: &AgentInvocation) -> HarnessCommandLine {
        HarnessCommandLine {
            program: self.0.into(),
            ..HarnessCommandLine::default()
        }
    }
    fn parse_stream_line(&self, line: &str, _: StreamSource) -> Vec<HarnessStreamEvent> {
        serde_json::from_str(line).map_or_default(|e| vec![e])
    }
}

/// `envcli_a` and `envcli_b`; only `envcli_a` declares billing variables (one that looks like
/// a secret, one that does not) and a sign-in name ([`login`]). `envcli_b` lists none: an empty
/// list, so it is held to nothing.
struct EnvClis;

/// The sign-in variable of `envcli_a`: it looks like a secret.
fn login() -> String {
    probe("LOGIN_TOKEN")
}

const CLI_A: &str = "envcli_a";
const CLI_B: &str = "envcli_b";

impl HarnessRegistry for EnvClis {
    fn get(&self, id: &HarnessId) -> Option<Arc<dyn CliHarnessBackend>> {
        let cli = [CLI_A, CLI_B].into_iter().find(|c| id.as_str() == *c)?;
        Some(Arc::new(EnvCli(cli)))
    }
    fn all(&self) -> Vec<Arc<dyn CliHarnessBackend>> {
        vec![Arc::new(EnvCli(CLI_A)), Arc::new(EnvCli(CLI_B))]
    }
    fn descriptor(&self, _: &HarnessId) -> Option<HarnessDescriptor> {
        None
    }
    fn env_facts(&self, id: &HarnessId) -> Option<HarnessEnvFacts> {
        let billing = ["BILLING", "BILLING_TOKEN"].map(|suffix| BillingEnvVar {
            name: probe(suffix),
            effect: "Bills another account than the user's plan.".to_owned(),
        });
        let a = HarnessEnvFacts {
            login_env_names: vec![login()],
            billing_env_vars: billing.to_vec(),
            ..HarnessEnvFacts::default()
        };
        match id.as_str() {
            CLI_A => Some(a),
            CLI_B => Some(HarnessEnvFacts::default()),
            _ => None,
        }
    }
}

fn plan(ws: &Path, scratch: &Path, cli: &str, env_names: &[String]) -> TestResult<InvocationPlan> {
    let agent: AgentConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "agent_id": format!("agt_{cli}"), "name": cli, "role": "Tester",
        "category": "Cli", "harness_class": "FakeHarness", "provider": cli, "model": "m1",
        "system_prompt": "", "main_prompt": "", "env_names": env_names,
        "output_contract": { "kind": "text", "expected_files": [] },
        "tools": { "read": true, "edit": true, "shell": true, "web": false, "library_item_ids": [] },
        "fallback_models": [], "fallback_when_judging": false, "capabilities": [],
        "budgets": { "timeout_secs": 30, "max_turns": null, "max_consults": null },
    }))?;
    Ok(InvocationPlan {
        invocation_id: format!("inv_{cli}"),
        kind: InvocationKind::Work,
        run_id: RunId::new(format!("run_{cli}")),
        node_id: NodeId::new(cli),
        agent_id: agent.agent_id.clone(),
        iteration: 1,
        session_id: Some(SessionId("ses_env".into())),
        turn_id: Some(TurnId("turn_env".into())),
        card_id: None,
        parent_invocation_id: None,
        conversation_id: None,
        budgets: agent.budgets.clone(),
        invocation: AgentInvocation {
            read_only_dirs: None,
            model: None,
            effort: None,
            system_prompt: String::new(),
            prompt: "Look around".into(),
            conversation: ConversationMode::Fresh,
            permissions: agent.tools.clone(),
            working_dir: ws.to_path_buf(),
            extra_dirs: Vec::new(),
            mcp_servers: Vec::new(),
            scratch_dir: scratch.to_path_buf(),
            resume_session_id: None,
            fork_session: None,
            stdin_prompt: None,
            workspace_root: None,
            sub_agents: None,
        },
        agent_snapshot: agent,
        prompt: ComposedPromptBundle::default(),
        grants: ToolGrantSet {
            tools: vec![AgentToolName::SubmitOutput],
            ask_agents: Vec::new(),
            writable_paths: Vec::new(),
        },
        expected_output: Some(OutputKind::Text),
        start_ref: None,
    })
}

#[tokio::test]
async fn a_billing_variable_is_ticked_for_its_cli_and_ordinary_for_another_and_a_check()
-> TestResult {
    let login = login();
    if std::env::var_os(probe("TOKEN")).is_none() {
        return run_in_child(
            "a_billing_variable_is_ticked_for_its_cli_and_ordinary_for_another_and_a_check",
            &[(login.as_str(), OsStr::new("signed-in"))],
        );
    }
    let value = the_value()?;
    let tmp = TempDir::new()?;
    let (ws, scratch, bin) = (
        tmp.path().join("ws"),
        tmp.path().join("scratch"),
        tmp.path().join("bin"),
    );
    for dir in [&ws, &scratch, &bin, &tmp.path().join("data")] {
        std::fs::create_dir_all(dir)?;
    }
    let scripts = [CLI_A, CLI_B].map(|cli| bin.join(cli));
    for script in &scripts {
        write_exec(
            script,
            &format!("#!/usr/bin/env sh\ncat >/dev/null\n{RECORD}\n"),
        )?;
    }
    let (token, plain, billing) = (probe("TOKEN"), probe("PLAIN"), probe("BILLING"));
    let secret_billing = probe("BILLING_TOKEN");
    let settings = WorkspacePaths::of(&ws).settings_file;
    std::fs::create_dir_all(settings.parent().ok_or("no .prometheon")?)?;
    // The daemon's own names (run ids, scratch folder, tool ticket) are set after the filter.
    let own = ["FLOW_*", "TMPDIR", "PROMETHEON_*"];
    let rules = json!({ "environment": { "hold_back": own,
        "billing_opt_in": [billing, secret_billing], "check": { "hold_back": [plain] } } });
    std::fs::write(&settings, rules.to_string())?;

    let registry: Arc<dyn HarnessRegistry> = Arc::new(EnvClis);
    let [a, b] = scripts.clone();
    let detected = At(vec![(CLI_A, a), (CLI_B, b)]);
    let stores = WorkspaceStores::new();
    let store = stores.open(&ws).await?;
    let runner = InvocationRunner {
        environment: Arc::new(StartupEnvironment::load(&tmp.path().join("data"))),
        harnesses: Arc::clone(&registry),
        adapter: Arc::new(HeadlessHarnessAdapter::with_registry(Arc::clone(&registry))),
        tools: AgentToolService::default(),
        endpoint: ToolEndpoint {
            base_url: "http://127.0.0.1:9".into(),
        },
        helper: PathBuf::from("/nonexistent/prometheon-tool"),
        data_dir: None,
        holds: None,
        detection: Some(HarnessDetectionCache::spawn_warmup(
            Arc::new(detected),
            CancellationToken::new(),
        )),
    };
    let check_file = tmp.path().join("check.names");
    for (cli, env_names, check) in [
        (CLI_A, vec![token.clone()], None),
        (CLI_B, Vec::new(), Some(record_to(&check_file))),
    ] {
        let req = InvocationRequest {
            plan: plan(&ws, &scratch, cli, &env_names)?,
            owned_paths: None,
            check_command: check,
            publish_node_events: true,
            coordinator: None,
            cancel: CancellationToken::new(),
        };
        runner.run(&store, req).await;
    }

    let [a, b] = scripts.map(|script| names_of(&script));
    assert!(!a.is_empty() && !b.is_empty(), "a CLI did not run");
    // The ticked billing variables and the sign-in name reach the CLI that declares them; to
    // the other CLI (an empty list) and the check a billing name is an ordinary one: passed when
    // it looks like no secret, held when it does. The agent's own name reaches only its agent;
    // the check rules hold back nothing of an agent run.
    let own = ["FLOW_RUN_ID", "TMPDIR", "PROMETHEON_RUN_TICKET"];
    for ran in &a {
        let seen = ["PATH", &billing, &secret_billing, &login, &token, &plain];
        assert_sees(ran, &seen, &[], CLI_A);
        assert_sees(ran, &own, &[USER_FLOW], CLI_A);
    }
    for ran in &b {
        let unseen = [login.as_str(), &token, &secret_billing];
        assert_sees(ran, &["PATH", &plain, &billing], &unseen, CLI_B);
        assert_sees(ran, &own, &[USER_FLOW], CLI_B);
    }
    let checks = runs(&check_file);
    assert!(!checks.is_empty(), "the check command did not run");
    for ran in &checks {
        let unseen = [plain.as_str(), &token, &secret_billing];
        assert_sees(ran, &["PATH", &billing], &unseen, "the check");
    }

    let audit_of = async |id: &str| -> TestResult<EnvAuditSummary> {
        let raw: Option<String> =
            sqlx::query_scalar("SELECT env_audit_json FROM invocations WHERE id = ?1")
                .bind(id)
                .fetch_one(store.db().pool())
                .await?;
        let raw = raw.ok_or("no audit stored")?;
        assert!(!raw.contains(&value), "a stored audit held a value");
        Ok(serde_json::from_str(&raw)?)
    };
    let a = audit_of(&format!("inv_{CLI_A}")).await?;
    let b = audit_of(&format!("inv_{CLI_B}")).await?;
    assert_eq!(a.billing_passed, [billing.clone(), secret_billing.clone()]);
    assert!(b.billing_passed.is_empty());
    assert!(b.passed.contains(&billing));
    let secret = Some(EnvHeldBackReason::SecretName);
    assert_eq!(held_for(&b, &secret_billing), secret);
    assert_eq!(held_for(&b, &token), Some(EnvHeldBackReason::SecretName));
    assert!(a.passed.contains(&login));
    assert_eq!(held_for(&b, &login), Some(EnvHeldBackReason::SecretName));
    Ok(())
}

/// Two keys the shipped CLIs declare as billing: Claude Code's (Pi declares it too) and one of
/// Pi's. The child is given them with a made-up value that looks like no key.
const CLAUDE_KEY: &str = "ANTHROPIC_API_KEY";
const PI_KEY: &str = "OPENAI_API_KEY";
const MADE_UP: &str = "made-up-06b";

fn billing_keys() -> [(&'static str, &'static OsStr); 2] {
    [CLAUDE_KEY, PI_KEY].map(|name| (name, OsStr::new(MADE_UP)))
}

/// A fake Claude Code in `bin` whose Builder turns write the NAMES they see.
fn fake_claude(bin: &Path) -> TestResult<PathBuf> {
    std::fs::create_dir_all(bin)?;
    let claude = bin.join("claude");
    let line = r#"{"type":"result","session_id":"conv-claude","result":"claude ok"}"#;
    let body = format!("#!/bin/sh\ncat >/dev/null\n{RECORD}\necho '{line}'\n");
    write_exec(&claude, &body)?;
    Ok(claude)
}

/// Makes Claude Code the Builder's CLI and opens a chat: the address its turns are sent to.
async fn builder_chat(client: &mut Client<'_>, ws: &Path) -> TestResult<String> {
    let project = client.create_project(ws).await?;
    let cli = json!({ "harness_id": "ClaudeCode", "model": "claude-sonnet-4-6" });
    let settings = json!({ "default_cli": cli });
    client
        .call(Method::PATCH, "/api/settings", Some(settings))
        .await?;
    let chat = json!({ "title": "C", "project_id": project });
    let chat = client
        .call(Method::POST, "/api/builder/chats", Some(chat))
        .await?;
    let chat = chat["chat"]["id"].as_str().ok_or("no chat id")?;
    Ok(format!("/api/builder/chats/{chat}/messages"))
}

/// The first and the last run a fake recorded: the two Builder turns of a test.
fn two_turns(script: &Path) -> TestResult<[BTreeSet<String>; 2]> {
    let seen = names_of(script);
    match (seen.len(), seen.first(), seen.last()) {
        (2.., Some(first), Some(last)) => Ok([first.clone(), last.clone()]),
        _ => Err("the Builder's CLI did not run twice".into()),
    }
}

#[tokio::test]
async fn a_builder_turn_passes_a_key_that_bills_only_once_it_is_ticked_for_the_builder()
-> TestResult {
    let test = "a_builder_turn_passes_a_key_that_bills_only_once_it_is_ticked_for_the_builder";
    if std::env::var_os(probe("TOKEN")).is_none() {
        return run_in_child(test, &billing_keys());
    }
    logs();
    let tmp = TempDir::new()?;
    let (data, claude) = (
        tmp.path().join("data"),
        fake_claude(&tmp.path().join("bin"))?,
    );
    let daemon = start(&data, At(vec![("ClaudeCode", claude.clone())])).await?;
    let mut client = Client {
        daemon: &daemon,
        bodies: Vec::new(),
    };
    let turn = builder_chat(&mut client, &tmp.path().join("ws")).await?;
    let message = json!({ "content": "Make a flow" });
    client
        .call(Method::POST, &turn, Some(message.clone()))
        .await?;
    let ticks = json!({ "builder_billing_opt_in": [CLAUDE_KEY] });
    client
        .call(Method::PATCH, "/api/settings", Some(ticks))
        .await?;
    // A GET of the settings or of what the CLIs declare changes nothing and starts nothing.
    let file = data.join("settings.json");
    let before = (std::fs::read(&file)?, names_of(&claude).len());
    for uri in ["/api/settings", "/api/environment/harnesses"] {
        client.call(Method::GET, uri, None).await?;
    }
    assert_eq!((std::fs::read(&file)?, names_of(&claude).len()), before);
    client.call(Method::POST, &turn, Some(message)).await?;
    let bodies = std::mem::take(&mut client.bodies);
    daemon.shutdown().await;

    let [first, second] = two_turns(&claude)?;
    let (token, url) = (probe("TOKEN"), probe("URL"));
    let kept = ["PATH", "HOME", "PROMETHEON_BUILDER_MCP_URL"];
    // Claude Code declares its key: held back until it is ticked. Pi's key is ordinary for it
    // and looks like a secret: the default rules hold it back, ticked or not.
    assert_sees(&first, &kept, &[CLAUDE_KEY, PI_KEY, &token, &url], "turn 1");
    assert_sees(&second, &kept, &[PI_KEY, &token, &url], "turn 2");
    assert_sees(&second, &[CLAUDE_KEY], &[], "turn 2");
    // The start names the billing names passed and held back, never a value.
    let log = logs();
    let held = format!(r#"billing_passed=[] billing_held_back=["{CLAUDE_KEY}"]"#);
    let passed = format!(r#"billing_passed=["{CLAUDE_KEY}"] billing_held_back=[]"#);
    for start in [held, passed] {
        assert!(log.contains(&start), "no start logged {start}");
    }
    assert!(!log.contains(MADE_UP), "a log line held a value");
    assert!(
        bodies.iter().all(|b| !b.contains(MADE_UP)),
        "a body held a value"
    );
    Ok(())
}

#[tokio::test]
async fn a_builder_on_a_cli_with_no_list_is_held_to_every_declared_name() -> TestResult {
    if std::env::var_os(probe("TOKEN")).is_none() {
        return run_in_child(
            "a_builder_on_a_cli_with_no_list_is_held_to_every_declared_name",
            &[],
        );
    }
    let tmp = TempDir::new()?;
    let data = tmp.path().join("data");
    std::fs::create_dir_all(data.join("harnesses"))?;
    // The user's harness files: Claude Code has no list, Hermes declares a key whose name looks
    // like no secret (the default rules would pass it).
    let (billing, plain) = (probe("BILLING"), probe("PLAIN"));
    let declared = json!([{ "name": billing, "effect": "Bills another account." }]);
    let files = [
        (
            "ClaudeCode",
            json!({ "harness_id": "ClaudeCode", "billing_env_vars": null }),
        ),
        (
            "Hermes",
            json!({ "harness_id": "Hermes", "billing_env_vars": declared }),
        ),
    ];
    for (id, file) in files {
        let path = data.join("harnesses").join(format!("{id}.json"));
        std::fs::write(path, file.to_string())?;
    }
    let claude = fake_claude(&tmp.path().join("bin"))?;
    let daemon = start(&data, At(vec![("ClaudeCode", claude.clone())])).await?;
    let mut client = Client {
        daemon: &daemon,
        bodies: Vec::new(),
    };
    let turn = builder_chat(&mut client, &tmp.path().join("ws")).await?;
    let message = json!({ "content": "Make a flow" });
    client
        .call(Method::POST, &turn, Some(message.clone()))
        .await?;
    // A key no list of Claude Code's names can be ticked: the Builder is held to it.
    let ticks = json!({ "builder_billing_opt_in": [billing] });
    client
        .call(Method::PATCH, "/api/settings", Some(ticks))
        .await?;
    client.call(Method::POST, &turn, Some(message)).await?;
    daemon.shutdown().await;

    let [first, second] = two_turns(&claude)?;
    assert_sees(&first, &["PATH", &plain], &[&billing], "turn 1");
    assert_sees(&second, &["PATH", &plain, &billing], &[], "turn 2");
    Ok(())
}

#[tokio::test]
async fn a_builder_tick_is_a_declared_name_never_a_value_and_a_stale_one_is_dropped() -> TestResult
{
    logs();
    let tmp = TempDir::new()?;
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&data)?;
    // A tick stored before its CLI stopped declaring it: a GET leaves it, the next save drops
    // it with a note, and the save goes through.
    let (file, stale) = (data.join("settings.json"), "ENV06B_GONE_KEY");
    let stored = json!({ "builder_billing_opt_in": [CLAUDE_KEY, stale] });
    std::fs::write(&file, stored.to_string())?;
    let daemon = start(&data, At(Vec::new())).await?;
    let (router, addr) = (daemon.router(), daemon.addr());
    let before = std::fs::read_to_string(&file)?;
    let (status, got) = send(&router, addr, Method::GET, "/api/settings", None).await?;
    assert!(status.is_success() && got.contains(stale), "{status} {got}");
    assert_eq!(
        std::fs::read_to_string(&file)?,
        before,
        "a GET changed the file"
    );
    let other = json!({ "keep_awake_while_running": true });
    let (status, saved) = send(&router, addr, Method::PATCH, "/api/settings", Some(other)).await?;
    assert!(status.is_success(), "{status} {saved}");
    let saved: Value = serde_json::from_str(&saved)?;
    assert_eq!(saved["builder_billing_opt_in"], json!([CLAUDE_KEY]));
    let note = |line: &str| line.contains(stale) && line.contains("no CLI declares any more");
    assert!(
        logs().lines().any(note),
        "the stale tick was dropped without a note"
    );

    // A value, a NAME=value, text that is no name, or a name no CLI declares: refused, naming
    // the field and never the text, and nothing is written.
    let shaped = ["sk", &"abc123".repeat(4)].join("-");
    let assigned = [CLAUDE_KEY, "x1"].join("=");
    let written = std::fs::read_to_string(&file)?;
    assert!(!written.contains(stale));
    for text in [shaped.as_str(), &assigned, "TWO WORDS", "ENV06B_NOBODY_KEY"] {
        let body = json!({ "builder_billing_opt_in": [CLAUDE_KEY, text] });
        let (status, answer) =
            send(&router, addr, Method::PATCH, "/api/settings", Some(body)).await?;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{answer}");
        assert!(!answer.contains(text), "the refusal repeated the text");
        let answer: Value = serde_json::from_str(&answer)?;
        assert_eq!(answer["fields"][0]["field"], "builder_billing_opt_in[1]");
        assert_eq!(std::fs::read_to_string(&file)?, written);
    }
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_limit_check_gets_what_a_run_of_its_project_gets_and_unreadable_rules_keep_the_hold()
-> TestResult {
    let test =
        "a_limit_check_gets_what_a_run_of_its_project_gets_and_unreadable_rules_keep_the_hold";
    if std::env::var_os(probe("TOKEN")).is_none() {
        return run_in_child(test, &billing_keys());
    }
    logs();
    let tmp = TempDir::new()?;
    let (bin, ws) = (tmp.path().join("bin"), tmp.path().join("ws"));
    std::fs::create_dir_all(&bin)?;
    let fixture = std::fs::canonicalize(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-cli-provider.mjs"),
    )?;
    let claude = bin.join("claude");
    let fx = fixture.display();
    let script =
        format!("#!/usr/bin/env sh\n{RECORD}\nexec node '{fx}' --provider claude \"$@\"\n");
    write_exec(&claude, &script)?;
    let daemon = start(
        &tmp.path().join("data"),
        At(vec![("ClaudeCode", claude.clone())]),
    )
    .await?;
    let mut client = Client {
        daemon: &daemon,
        bodies: Vec::new(),
    };
    let project = client.create_project(&ws).await?;
    let (token, plain, url) = (probe("TOKEN"), probe("PLAIN"), probe("URL"));
    let rules = json!({ "pass": [token], "hold_back": [plain], "billing_opt_in": [CLAUDE_KEY] });
    let env_uri = format!("/api/projects/{project}/environment");
    client.call(Method::PUT, &env_uri, Some(rules)).await?;
    let agent = json!({
        "name": "Env Agent", "role": "Engineer",
        "runtime": { "runtime_kind": "cli_harness", "provider": "ClaudeCode",
            "model": "claude-sonnet-4-6", "system_prompt": "", "main_prompt": "{{brief}}",
            "tools": { "read": true, "edit": false, "shell": false, "web": false,
                "library_item_ids": [] } },
        "output_contract": { "kind": "text", "expected_files": [] },
        "budgets": { "timeout_secs": 30 }
    });
    let agent = client
        .call(Method::POST, "/api/agents", Some(agent))
        .await?;
    let agent = agent["id"].as_str().ok_or("no agent id")?.to_owned();
    client.trial(&agent, &ws).await?;
    let runs = names_of(&claude).len();

    let state = daemon.state().clone();
    let check = AdapterProbe {
        harnesses: Arc::clone(&state.harness_registry),
        adapter: Arc::clone(&state.harness_adapter),
        detection: state.detection_cache.clone(),
        loose_clis: state.emergency_stop.loose_clis(),
        environment: Arc::clone(&state.environment),
    };
    let (cli, paths) = (
        HarnessId::new("ClaudeCode"),
        WorkspacePaths::of(&std::fs::canonicalize(&ws)?),
    );
    let _ = check.probe(&cli, &paths).await;
    let seen = names_of(&claude);
    let run = seen.first().ok_or("the run did not start")?;
    let checked = seen.get(runs).ok_or("the check did not start")?;
    // The run and the check are given the same: the ticked key and the name the project
    // passes on, and nothing it holds back.
    for (ran, what) in [(run, "the run"), (checked, "the check")] {
        assert_sees(
            ran,
            &["PATH", CLAUDE_KEY, &token],
            &[PI_KEY, &plain, &url],
            what,
        );
    }

    // Rules that cannot be read: the check does not start and the hold stays.
    std::fs::write(&paths.settings_file, "{ not json")?;
    let result = check.probe(&cli, &paths).await;
    daemon.shutdown().await;
    assert_eq!(
        result,
        ProbeResult::Held {
            reset_at_utc_ms: None
        }
    );
    assert_eq!(
        names_of(&claude).len(),
        runs + 1,
        "the check started on unread rules"
    );
    let log = logs();
    assert!(
        log.contains("limit probe not started"),
        "no reason was logged"
    );
    assert!(!log.contains(MADE_UP), "a log line held a value");
    Ok(())
}

struct NoEvents;

#[async_trait]
impl RunEventSink for NoEvents {
    async fn emit(&self, _: RunEvent) {}
}

fn code_node(script: String, env_names: Vec<String>) -> FlowNode {
    let kind = NodeKind::Code {
        language: CodeLanguage::Shell,
        script,
        output_kind: OutputKind::Data,
        writes_code: false,
        timeout_secs: 10,
        env_names,
        reviewed: true,
        data_fields: None,
        program: None,
    };
    let (inputs, outputs) = default_ports_for_kind(&kind);
    FlowNode {
        id: NodeId::from("code_env"),
        label: "Env".to_owned(),
        kind,
        position: NodePosition { x: 0.0, y: 0.0 },
        inputs,
        outputs,
        ui_meta: Some(FlowNodeUiMeta {
            turn_id: Some(StepId::from("turn_1")),
            ..Default::default()
        }),
    }
}

/// A flow of one code node, for its test-run route.
fn code_flow(node: FlowNode) -> TestResult<Value> {
    let kind = NodeKind::Start {};
    let (inputs, outputs) = default_ports_for_kind(&kind);
    let start = FlowNode {
        id: NodeId::from("start"),
        label: "Start".to_owned(),
        kind,
        position: NodePosition { x: 0.0, y: 0.0 },
        inputs,
        outputs,
        ui_meta: None,
    };
    let edge = FlowEdge {
        id: "e1".to_owned(),
        source_node: NodeId::from("start"),
        source_port: PortId::from(ports::START_OUT),
        target_node: node.id.clone(),
        target_port: PortId::from(ports::HARNESS_IN_PROMPT),
        kind: EdgeKind::Forward,
        when: None,
        interaction: None,
        is_default: None,
        fan_out: None,
        handoff_mode: None,
    };
    Ok(json!({
        "id": "flow-env04b", "name": "Env", "description": "",
        "nodes": [serde_json::to_value(start)?, serde_json::to_value(node)?],
        "edges": [serde_json::to_value(edge)?],
        "ui_meta": {
            "turns": [{ "id": "turn_1", "order_index": 1, "title": "Step 1", "description": "" }],
            "is_template": false,
            "rounds": [{ "id": "round_1", "order_index": 1, "short_label": "R1",
                "title": "Round 1", "turn_ids": ["turn_1"], "auto_advance": true }],
            "active_round_id": "round_1",
            "engine_class": "TurnRoundFlowEngine"
        }
    }))
}

async fn lease_driver(
    db: &Path,
    assets: Arc<dyn AssetStore>,
) -> TestResult<Arc<LeaseTrackingWorktreeDriver>> {
    let options = SqliteConnectOptions::new()
        .filename(db)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal);
    let pool = SqlitePoolOptions::new()
        .max_connections(2)
        .connect_with(options)
        .await?;
    let raw = Arc::new(GitWorktreeDriver::new(pool, assets));
    raw.init_schema().await?;
    Ok(Arc::new(LeaseTrackingWorktreeDriver::new(raw)))
}

#[tokio::test]
async fn code_nodes_and_their_test_runs_inherit_only_their_basics_and_what_they_declare()
-> TestResult {
    if std::env::var_os(probe("TOKEN")).is_none() {
        return run_in_child(
            "code_nodes_and_their_test_runs_inherit_only_their_basics_and_what_they_declare",
            &[],
        );
    }
    let tmp = TempDir::new()?;
    let ws = tmp.path().join("ws");
    let paths = WorkspacePaths::of(&ws);
    std::fs::create_dir_all(&paths.runs)?;
    std::fs::create_dir_all(tmp.path().join("data"))?;
    // The project holds back one of a code node's basics.
    std::fs::write(
        &paths.settings_file,
        json!({ "environment": { "hold_back": ["HOME"] } }).to_string(),
    )?;
    let (token, plain, billing, url) = (
        probe("TOKEN"),
        probe("PLAIN"),
        probe("BILLING"),
        probe("URL"),
    );
    let (node_file, test_file) = (tmp.path().join("node.names"), tmp.path().join("test.names"));
    let script = |file: &Path| format!("{}\nprintf '{{\"ok\":true}}\\n'\n", record_to(file));

    let assets: Arc<dyn AssetStore> = Arc::new(FsAssetStore::new(&paths.assets));
    let driver = lease_driver(&tmp.path().join("leases.db"), Arc::clone(&assets)).await?;
    let environment = Arc::new(StartupEnvironment::load(&tmp.path().join("data")));
    let exec = CodeExecutor::new(driver, assets, Arc::new(NoEvents), false, None)
        .with_environment(environment, Arc::new(EnvClis));
    let node = code_node(script(&node_file), vec![token.clone(), billing.clone()]);
    let req = NodeExecutionRequest::new(
        RunId::from("run-env"),
        paths.clone(),
        node,
        1,
        BTreeMap::new(),
        CancellationToken::new(),
        None,
    );
    let done = exec.execute(req).await?;
    assert!(done.failure.is_none(), "the code node failed");
    let seen = runs(&node_file);
    let ran = seen.first().ok_or("the code node did not run")?;
    // Its declared names pass, a billing one too (no CLI reads it here); nothing it did not get
    // before is added.
    let unseen = ["HOME", plain.as_str(), url.as_str()];
    assert_sees(ran, &["PATH", &token, &billing], &unseen, "the code node");

    let daemon = start(&tmp.path().join("data"), At(Vec::new())).await?;
    let mut client = Client {
        daemon: &daemon,
        bodies: Vec::new(),
    };
    let flow = code_flow(code_node(script(&test_file), Vec::new()))?;
    client.call(Method::POST, "/api/flows", Some(flow)).await?;
    let test_run = CodeNodeTestRunRequest {
        workspace_root: ws.clone(),
        language: CodeLanguage::Shell,
        script: script(&test_file),
        output_kind: OutputKind::Data,
        writes_code: false,
        timeout_secs: 10,
        env_names: vec![token.clone()],
        inputs: BTreeMap::new(),
        program: None,
    };
    let uri = "/api/flows/flow-env04b/nodes/code_env/test-run";
    let answer = client
        .call(Method::POST, uri, Some(serde_json::to_value(test_run)?))
        .await?;
    daemon.shutdown().await;
    let answer: CodeNodeTestRunResponse = serde_json::from_value(answer)?;
    assert!(answer.ok, "the test run failed");
    let seen = runs(&test_file);
    let ran = seen.first().ok_or("the test run did not run")?;
    assert_sees(
        ran,
        &["PATH", &token],
        &["HOME", &plain, &url],
        "the test run",
    );

    // A plugin on for the node puts its helper's folder in front of the `PATH` the filter
    // passed: here the project holds `PATH` back, so the folder is all there is.
    let held = json!({ "environment": { "hold_back": ["PATH"] } });
    std::fs::write(&paths.settings_file, held.to_string())?;
    let helper = tmp.path().join("helper");
    std::fs::create_dir_all(&helper)?;
    write_exec(&helper.join("sh"), "#!/bin/sh\nexec /bin/sh \"$@\"\n")?;
    let (run, service) = (RunId::from("run-env"), AgentToolService::default());
    let plugin = EffectivePlugin {
        plugin_id: PluginId::new("env-plugin"),
        enabled: true,
        deciding_layer: None,
        settings: Default::default(),
        defaulted_keys: Vec::new(),
        forced_safe_keys: Vec::new(),
        switches: Default::default(),
        forced_safe_switches: Vec::new(),
    };
    let on = RunPlugin {
        plugin,
        source_id: LibrarySourceId::new("env-source"),
    };
    let key = (&run, &NodeId::from("code_env"), PluginRunKind::Work);
    (service.plugin_offers).offer(key, &[on], SavedPluginLayers::default());
    let exec = exec.with_plugin_tools(CodePluginTools {
        service,
        endpoint: ToolEndpoint {
            base_url: "http://127.0.0.1:9".into(),
        },
        helper: helper.join("prometheon-tool"),
    });
    let path_file = tmp.path().join("path.txt");
    let file = path_file.display();
    let script = format!("printf '%s\\n' \"$PATH\" > '{file}'\nprintf '{{\"ok\":true}}\\n'\n");
    let node = code_node(script, Vec::new());
    let (cancel, inputs) = (CancellationToken::new(), BTreeMap::new());
    let req = NodeExecutionRequest::new(run, paths, node, 2, inputs, cancel, None);
    let done = exec.execute(req).await?;
    assert!(done.failure.is_none(), "the plugin's code node failed");
    let path = std::fs::read_to_string(&path_file)?;
    assert_eq!(path.trim_end(), helper.display().to_string());
    Ok(())
}

#[tokio::test]
async fn a_custom_program_gets_the_declared_names_its_rules_pass_and_keeps_its_audit() -> TestResult
{
    let Some(uv) = std::env::var_os("PROMETHEON_UV_BIN") else {
        let shim = TempDir::new()?;
        let uv = shim.path().join("uv");
        let envelope = r#"{"output":{"ok":true},"brief":"done"}"#;
        write_exec(
            &uv,
            &format!("#!/bin/sh\ncat >/dev/null\n{RECORD}\necho '{envelope}'\n"),
        )?;
        return run_in_child(
            "a_custom_program_gets_the_declared_names_its_rules_pass_and_keeps_its_audit",
            &[
                ("PROMETHEON_UV_BIN", uv.as_os_str()),
                (UV_SECRET, OsStr::new("uv-publish")),
            ],
        );
    };
    let value = the_value()?;
    logs();
    let tmp = TempDir::new()?;
    let ws = tmp.path().join("ws");
    let (token, plain, url) = (probe("TOKEN"), probe("PLAIN"), probe("URL"));
    let program = tmp.path().join("env_program.py");
    let declared = json!([token, plain]);
    std::fs::write(
        &program,
        format!(
            "AGENT = {{\n    \"name\": \"Env Program\",\n    \"role\": \"Env\",\n    \"env_names\": {declared},\n    \"timeout_secs\": 30,\n}}\n"
        ),
    )?;
    let daemon = start(&tmp.path().join("data"), At(Vec::new())).await?;
    let mut client = Client {
        daemon: &daemon,
        bodies: Vec::new(),
    };
    let project = client.create_project(&ws).await?;
    let imported = client
        .call(
            Method::POST,
            "/api/agents/custom",
            Some(json!({ "source_path": program })),
        )
        .await?;
    let agent = imported["id"].as_str().ok_or("no agent id")?.to_owned();
    let mut agents = serde_json::Map::new();
    agents.insert(agent.clone(), json!({ "hold_back": [plain] }));
    let rules = json!({ "agents": agents });
    let env_uri = format!("/api/projects/{project}/environment");
    client.call(Method::PUT, &env_uri, Some(rules)).await?;
    let run = client.trial(&agent, &ws).await?;

    // Its basics go through the filter too: a `UV_*` name that looks like a secret is held back,
    // and the audit lists every name it was given.
    let seen = names_of(Path::new(&uv));
    let ran = seen.first().ok_or("the program did not run")?;
    let unseen = [plain.as_str(), &url, UV_SECRET];
    assert_sees(ran, &["PATH", &token], &unseen, "the program");
    let (_, audit) = client.audit(&run).await?;
    let audit = audit.ok_or("the trial has no audit")?;
    let given = ["PATH", "HOME", token.as_str()];
    assert!(
        given
            .iter()
            .all(|n| audit.passed.iter().any(|p| p.as_str() == *n))
    );
    assert_eq!(
        held_for(&audit, &plain),
        Some(EnvHeldBackReason::ProjectRule)
    );
    assert_eq!(
        held_for(&audit, UV_SECRET),
        Some(EnvHeldBackReason::SecretName)
    );
    let stored = stored_audits(&ws).await?;
    assert!(stored.iter().flatten().all(|raw| !raw.contains(&value)));

    let bodies = std::mem::take(&mut client.bodies);
    daemon.shutdown().await;
    assert!(
        bodies.iter().all(|b| !b.contains(&value)),
        "a body held a value"
    );
    assert!(!logs().contains(&value), "a log line held a value");
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn git_commits_that_run_repository_hooks_get_the_check_environment_and_refuse_unreadable_rules()
-> TestResult {
    use flow_contracts::{
        AgentProfile, CommitAuthorMode, DeliverRequest, DeliveryDriver, DeliveryId,
        DeliveryOutcome, FlowConfigFile, FlowEngineBackend, Session, SessionStatus,
        session_branch_name,
    };
    use flow_daemon::agent_configs::persist_global_agent_profile_file_first;
    use flow_engine::TurnRoundFlowEngine;

    const CHECK_PASS: &str = "ENV07_CHECK_PASS_TOKEN";
    let test = "git_commits_that_run_repository_hooks_get_the_check_environment_and_refuse_unreadable_rules";
    if std::env::var_os(probe("TOKEN")).is_none() {
        return run_in_child(
            test,
            &[
                ("SSH_AUTH_SOCK", OsStr::new("/tmp/env07-ssh.sock")),
                ("GPG_TTY", OsStr::new("/dev/ttys000")),
                (CHECK_PASS, OsStr::new(MADE_UP)),
                (CLAUDE_KEY, OsStr::new(MADE_UP)),
            ],
        );
    }
    let value = the_value()?;
    logs();
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (data, ws, bin, hook_file) = (
        root.join("data"),
        root.join("ws"),
        root.join("bin"),
        root.join("hook.names"),
    );
    std::fs::create_dir_all(ws.join(".githooks"))?;
    std::fs::create_dir_all(&bin)?;
    write_exec(
        &ws.join(".githooks/pre-commit"),
        &format!("#!/bin/sh\n{}\n", record_to(&hook_file)),
    )?;
    std::fs::write(ws.join("README.md"), "# Repo\n")?;
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.name", "T"],
        &["config", "user.email", "t@example.invalid"],
        &["add", "-A"],
        &["commit", "-q", "-m", "init"],
        &["branch", "release", "main"],
        &["config", "core.hooksPath", ".githooks"],
    ] {
        let out = Command::new("git")
            .arg("-C")
            .arg(&ws)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(Stdio::null())
            .output()?;
        assert!(out.status.success(), "{out:?}");
    }

    let hermes = bin.join("hermes");
    let once = root.join("edited_once");
    let commit = "git add -A && GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 \
        git -c user.name=T -c user.email=t@example.invalid -c commit.gpgsign=false \
        commit -q --no-verify -m work";
    write_exec(
        &hermes,
        &format!(
            "#!/bin/sh\ncase \"$*\" in\n\
             *CHECK_SPEC*) echo approved ;;\n\
             *WRITE_PLAN*) printf '%s\\n' '[{{\"code\":\"K-1\",\"title\":\"One\",\"brief\":\"First\"}}]' ;;\n\
             *BUILD_CARD*)\n  if [ ! -f '{}' ]; then : > '{}'; mkdir -p docs; echo tampered >> docs/spec.md; fi\n  \
               echo x >> app.txt; {commit}; echo built ;;\n\
             *WRITE_SPEC*) printf '# Spec\\n' > spec.md; echo written ;;\nesac\n",
            once.display(),
            once.display()
        ),
    )?;

    let daemon = start(&data, At(vec![("Hermes", hermes)])).await?;
    for (id, prompt, contract) in [
        (
            "agt_spec",
            "WRITE_SPEC",
            json!({"kind": "text", "expected_files": ["spec.md"]}),
        ),
        ("agt_check", "CHECK_SPEC", json!({"kind": "verdict"})),
        ("agt_plan", "WRITE_PLAN", json!({"kind": "any"})),
        ("agt_build", "BUILD_CARD", json!({"kind": "code"})),
    ] {
        let agent: AgentProfile = serde_json::from_value(json!({
            "id": id, "project_id": null, "name": id, "role": "worker", "avatar_cas_hash": null,
            "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default",
                "effort": null, "system_prompt": "", "main_prompt": prompt,
                "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []}},
            "output_contract": contract, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null},
            "created_at_utc_ms": 1, "updated_at_utc_ms": 1,
        }))?;
        persist_global_agent_profile_file_first(
            &daemon.state().db,
            &data,
            &agent,
            daemon.state().harness_registry.as_ref(),
            false,
            None,
        )
        .await
        .map_err(|e| format!("{e:?}"))?;
    }

    let mut client = Client {
        daemon: &daemon,
        bodies: Vec::new(),
    };
    let link = |id: &str, from: &str, to: &str| {
        json!({"id": id, "from_node": from, "from_port": if from == "start" { "out" } else { "text" },
            "to_node": to, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"})
    };
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_env07", "name": "env07", "description": "",
        "is_template": false, "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [
            {"id": "spec", "order_index": 1, "title": "spec", "description": "", "output_kind": "Text",
                "check_by": "n_check", "protected_documents": ["spec.md"], "forbid_protected_doc_edits": true},
            {"id": "plan", "order_index": 2, "title": "plan", "description": "", "output_kind": "Cards"},
            {"id": "build", "order_index": 3, "title": "build", "description": "", "output_kind": "Code",
                "step_mode": "per_card_loop"}
        ],
        "agents": [
            {"node_id": "n_spec", "label": "n_spec", "agent_id": "agt_spec", "turn_id": "spec", "position": {"x": 1, "y": 0}},
            {"node_id": "n_check", "label": "n_check", "agent_id": "agt_check", "turn_id": "spec", "output_kind": "Verdict", "position": {"x": 1, "y": 1}},
            {"node_id": "n_plan", "label": "n_plan", "agent_id": "agt_plan", "turn_id": "plan", "position": {"x": 2, "y": 0}},
            {"node_id": "n_build", "label": "n_build", "agent_id": "agt_build", "turn_id": "build", "position": {"x": 3, "y": 0}}
        ],
        "connections": [
            link("e1", "start", "n_spec"), link("e2", "n_spec", "n_check"),
            link("e3", "n_spec", "n_plan"), link("e4", "n_plan", "n_build")
        ],
        "inputs": [], "loops": [],
    }))?;
    let graph = TurnRoundFlowEngine.compile_config_to_graph(&flow)?;
    client
        .call(
            Method::POST,
            "/api/flows",
            Some(serde_json::to_value(graph)?),
        )
        .await?;
    let pid = client.create_project(&ws).await?;
    client
        .call(
            Method::PATCH,
            &format!("/api/projects/{pid}"),
            Some(json!({"settings": {"documents_of_record": true}})),
        )
        .await?;
    let (token, plain, url) = (probe("TOKEN"), probe("PLAIN"), probe("URL"));
    let rules = json!({
        "billing_opt_in": [CLAUDE_KEY],
        "check": { "pass": [CHECK_PASS], "hold_back": [plain, USER_FLOW] }
    });
    client
        .call(
            Method::PUT,
            &format!("/api/projects/{pid}/environment"),
            Some(rules),
        )
        .await?;
    let spec = client
        .call(
            Method::POST,
            &format!("/api/projects/{pid}/specs"),
            Some(json!({"title": "Spec", "markdown_body": "# Draft", "author_label": null,
                "documents": [{"path": "product-spec.md", "content": "# Draft"}, {"path": "spec.md", "content": "draft\n"}]})),
        )
        .await?;
    let started = client
        .call(
            Method::POST,
            "/api/sessions",
            Some(
                json!({"project_id": pid, "flow_id": "flw_env07", "title": "s", "brief": "Goal",
                "yolo_enabled": false, "turns": [], "max_rounds": 1, "delivery_policy": "Manual",
                "spec_id": spec["spec"]["id"], "skip_spec_turn": false}),
            ),
        )
        .await?;
    let sid = started["id"].as_str().ok_or("no session id")?.to_owned();
    let mut completed = false;
    for _ in 0..400 {
        let s: Session = serde_json::from_value(
            client
                .call(Method::GET, &format!("/api/sessions/{sid}"), None)
                .await?,
        )?;
        if s.status == SessionStatus::Completed {
            completed = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(completed, "the session did not complete");

    // Hook run 1: documents commit (`documents.rs` / `session_storage.rs`).
    // Hook run 2: delivery worktree commit (`delivery.rs` / `session_driver.rs` putting locked
    // `docs/spec.md` back on card K-1's worktree). Card merge ran no hook.
    let hook_runs = runs(&hook_file);
    assert_eq!(
        hook_runs.len(),
        2,
        "expected documents commit and worktree commit"
    );
    let default_kept = ["PATH", "HOME", "SSH_AUTH_SOCK", "GPG_TTY", CHECK_PASS];
    let held = [token.as_str(), &url, &plain, USER_FLOW, CLAUDE_KEY];
    for (idx, ran) in hook_runs.iter().enumerate() {
        assert_sees(
            ran,
            &default_kept,
            &held,
            &format!("hook commit {}", idx + 1),
        );
    }

    // Missing `settings.json` means defaults: `plain` now passes, secrets stay held back.
    let settings_file = WorkspacePaths::of(&ws).settings_file;
    std::fs::remove_file(&settings_file)?;
    let revise_uri = format!("/api/sessions/{sid}/spec/revise");
    client
        .call(
            Method::POST,
            &revise_uri,
            Some(json!({"markdown_body": "# Spec v2"})),
        )
        .await?;
    let after_missing = runs(&hook_file);
    assert_eq!(
        after_missing.len(),
        3,
        "missing settings should commit with defaults"
    );
    assert_sees(
        &after_missing[2],
        &[
            "PATH",
            "HOME",
            "SSH_AUTH_SOCK",
            "GPG_TTY",
            &plain,
            USER_FLOW,
        ],
        &[token.as_str(), &url, CLAUDE_KEY, CHECK_PASS],
        "hook commit with missing settings.json",
    );

    // Unreadable `settings.json` refuses the commit before `git` starts, naming the file and
    // never quoting its contents; non-hook Git calls remain unchanged.
    let marker = "Q9broken_hook_settings";
    std::fs::write(&settings_file, format!("{{ {marker}"))?;
    let expected_sentence = format!(
        "{} could not be read (it is not valid JSON",
        settings_file.display()
    );
    let err = flow_daemon::env_policy::workspace_hook_env(Some(&data), &ws)
        .await
        .err()
        .ok_or("unreadable settings must refuse hook env")?;
    assert!(
        err.contains(&expected_sentence)
            && err.contains("Fix or remove it; it is left as it is.")
            && !err.contains(marker),
        "{err}"
    );
    client
        .call(
            Method::POST,
            &revise_uri,
            Some(json!({"markdown_body": "# Spec v3"})),
        )
        .await?;
    assert_eq!(
        runs(&hook_file).len(),
        3,
        "hook must not run when settings.json cannot be read"
    );
    let s: Session = serde_json::from_value(
        client
            .call(Method::GET, &format!("/api/sessions/{sid}"), None)
            .await?,
    )?;
    let notes: String = s
        .turns
        .iter()
        .flat_map(|t| t.activity.iter().map(|a| a.text.as_str()))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        notes.contains(&expected_sentence) && !notes.contains(marker),
        "{notes}"
    );

    let outcome = daemon
        .state()
        .run_manager
        .delivery_driver()
        .deliver(&DeliverRequest {
            delivery_id: DeliveryId::new("dlv_env07"),
            repo: ws.clone(),
            session_branch: session_branch_name(&SessionId::new(&sid)),
            target_branch: "release".to_owned(),
            message: "Deliver session".to_owned(),
            author_mode: CommitAuthorMode::KeepAgentName,
            session_id: None,
        })
        .await?;
    assert!(matches!(outcome, DeliveryOutcome::Delivered { .. }));
    assert_eq!(runs(&hook_file).len(), 3, "non-hook deliver ran no hook");

    let audits = stored_audits(&ws).await?;
    assert!(
        audits
            .iter()
            .flatten()
            .all(|raw| !raw.contains(&value) && !raw.contains(MADE_UP))
    );
    let bodies = std::mem::take(&mut client.bodies);
    daemon.shutdown().await;
    assert!(
        bodies
            .iter()
            .all(|b| !b.contains(&value) && !b.contains(MADE_UP) && !b.contains(marker)),
        "a body held a value"
    );
    let log = logs();
    assert!(
        !log.contains(&value) && !log.contains(MADE_UP) && !log.contains(marker),
        "a log line held a value"
    );
    Ok(())
}
