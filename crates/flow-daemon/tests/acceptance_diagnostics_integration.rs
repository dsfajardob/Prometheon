#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Diagnostics and recovery acceptance (QUALITY-02), over real loopback sockets to a daemon on
//! 127.0.0.1:0 with its own data folder and the fake CLI of
//! `tests/acceptance/fixtures/acceptance-flow.json`: the diagnostics report the Diagnostics page
//! reads (`GET /api/diagnostics`, `DiagnosticsReport`), a session socket that drops and
//! reconnects from the last seen sequence number misses and repeats nothing, and a request or
//! socket from a foreign Origin is refused. Expectations follow `docs/api-reference.md` (3.2),
//! `docs/development-and-testing.md` (the Origin check) and the wire contracts. Every wait is
//! on an event or a state with a bounded deadline.

mod support;

use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_contracts::{
    AgentProfile, CliProviderDetector, DiagnosticSeverity, DiagnosticsReport, EventPayload,
    ExtensionCompatibility, FlowConfigFile, FlowEngineBackend, HarnessDetection, HarnessId,
    LanguageTag, LibrarySourceKind, LoginState, PluginHostGrant, PluginId, PluginState, Session,
    SessionEvent, SessionStatus, StoredEvent,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, agent_configs::persist_global_agent_profile_file_first,
    start_daemon_with_detector,
};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const FIXTURE: &str = include_str!("../../../tests/acceptance/fixtures/acceptance-flow.json");
const DEADLINE: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(50);
const FOREIGN: &str = "https://evil.example";

struct FakeCli {
    harness: String,
    path: PathBuf,
}

#[async_trait]
impl CliProviderDetector for FakeCli {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new(self.harness.as_str()),
            installed: true,
            version: Some("1.0.0-fake".to_owned()),
            resolved_path: Some(self.path.clone()),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

/// A daemon on its own data folder and workspace, over the fixture's fake CLI. The shared setup
/// of every test here.
struct Setup {
    _root: TempDir,
    data: PathBuf,
    ws: PathBuf,
    state: PathBuf,
    fixture: Value,
    d: RunningDaemon,
}

impl Setup {
    async fn start() -> TestResult<Self> {
        let root = TempDir::new()?;
        let base = std::fs::canonicalize(root.path())?;
        let (data, ws, state) = (base.join("data"), base.join("ws"), base.join("cli"));
        for dir in [&data, &ws, &state] {
            std::fs::create_dir_all(dir)?;
        }
        let fixture: Value = serde_json::from_str(FIXTURE)?;
        let lines = fixture["fake_cli"].as_array().ok_or("no fake_cli")?;
        let script: Vec<&str> = lines.iter().filter_map(Value::as_str).collect();
        let script = script
            .join("\n")
            .replace("@STATE@", &state.display().to_string());
        let cli = state.join("cli");
        std::fs::write(&cli, script)?;
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
        let config = DaemonConfig {
            data_dir: data.clone(),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        };
        let harness = fixture["cli"]["harness_id"].as_str().ok_or("no harness")?;
        let detector = FakeCli {
            harness: harness.to_owned(),
            path: cli,
        };
        let d = start_daemon_with_detector(support::accepted(config), Arc::new(detector)).await?;
        Ok(Self {
            _root: root,
            data,
            ws,
            state,
            fixture,
            d,
        })
    }

    async fn api(&self, method: Method, uri: &str, body: Value) -> TestResult<Value> {
        let req = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, self.d.addr().to_string())
            .header(header::ORIGIN, self.d.origin())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&body)?))?;
        let resp = self.d.router().oneshot(req).await?;
        let status = resp.status();
        let bytes = to_bytes(resp.into_body(), 8 << 20).await?;
        let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        if !status.is_success() {
            return Err(format!("{uri}: {status} {value}").into());
        }
        Ok(value)
    }

    /// Saves the fixture's agents and `story`'s flow, makes the project and launches it.
    async fn launch(&self, story: &str) -> TestResult<Session> {
        let story = &self.fixture["stories"][story];
        let cli = &self.fixture["cli"];
        let tools = json!({"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []});
        for agent in self.fixture["agents"].as_array().ok_or("no agents")? {
            let profile: AgentProfile = serde_json::from_value(json!({
                "id": agent["id"], "project_id": null, "name": agent["name"], "role": "worker", "avatar_cas_hash": null,
                "runtime": {"runtime_kind": "cli_harness", "provider": cli["harness_id"], "model": cli["model"], "effort": null,
                    "system_prompt": "", "main_prompt": agent["prompt"], "tools": tools},
                "output_contract": agent["contract"], "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null},
                "created_at_utc_ms": 1, "updated_at_utc_ms": 1,
            }))?;
            let registry = self.d.state().harness_registry.as_ref();
            persist_global_agent_profile_file_first(
                &self.d.state().db,
                &self.data,
                &profile,
                registry,
                false,
                None,
            )
            .await
            .map_err(|e| format!("{e:?}"))?;
        }
        let list = |k: &str| story[k].as_array().cloned().unwrap_or_default();
        let steps: Vec<Value> = (list("steps").into_iter().enumerate())
            .map(|(i, mut step)| {
                step["order_index"] = json!(i + 1);
                step["description"] = json!("");
                step
            })
            .collect();
        let nodes: Vec<Value> = (list("nodes").into_iter().enumerate())
            .map(|(i, mut node)| {
                node["label"] = node["node_id"].clone();
                node["position"] = json!({"x": i + 1, "y": 0});
                node
            })
            .collect();
        let links: Vec<Value> = (list("links").iter().enumerate())
            .map(|(i, l)| {
                json!({"id": format!("e{i}"), "from_node": l[0], "from_port": l[1], "to_node": l[2],
                "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"})
            })
            .collect();
        let id = &story["flow_id"];
        let flow: FlowConfigFile = serde_json::from_value(json!({
            "schema_version": 1, "flow_id": id, "name": id, "description": "", "is_template": false,
            "engine_class": "TurnRoundFlowEngine",
            "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
            "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
            "turns": steps, "inputs": [], "loops": [], "agents": nodes, "connections": links,
        }))?;
        let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
        self.api(Method::POST, "/api/flows", graph).await?;
        let body = json!({"name": "Acceptance", "description": "", "root_path": self.ws});
        let project = self.api(Method::POST, "/api/projects", body).await?;
        let mut req = story["session"].clone();
        req["project_id"] = project["id"].clone();
        req["flow_id"] = id.clone();
        req["turns"] = json!([]);
        Ok(serde_json::from_value(
            self.api(Method::POST, "/api/sessions", req).await?,
        )?)
    }

    /// Polls `check` until it holds, failing after [`DEADLINE`].
    async fn until(&self, label: &str, check: impl Fn() -> bool) -> TestResult {
        let end = tokio::time::Instant::now() + DEADLINE;
        while tokio::time::Instant::now() < end {
            if check() {
                return Ok(());
            }
            tokio::time::sleep(POLL).await;
        }
        Err(format!("timed out waiting for {label}").into())
    }

    async fn wait_status(&self, s: &Session, want: SessionStatus) -> TestResult {
        let uri = format!("/api/sessions/{}", s.id);
        let end = tokio::time::Instant::now() + DEADLINE;
        while tokio::time::Instant::now() < end {
            let read: Session =
                serde_json::from_value(self.api(Method::GET, &uri, json!({})).await?)?;
            if read.status == want {
                return Ok(());
            }
            tokio::time::sleep(POLL).await;
        }
        Err(format!("the session never reached {want:?}").into())
    }

    /// Opens a WebSocket on `path` from `origin`: the stream, or the refused status line.
    async fn ws_open(&self, path: &str, origin: &str) -> TestResult<Result<TcpStream, String>> {
        let host = self.d.addr().to_string();
        let mut stream = TcpStream::connect(self.d.addr()).await?;
        let req = format!(
            "GET {path} HTTP/1.1\r\nHost: {host}\r\nOrigin: {origin}\r\nUpgrade: websocket\r\n\
             Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
             Sec-WebSocket-Version: 13\r\n\r\n"
        );
        stream.write_all(req.as_bytes()).await?;
        let head = read_head(&mut stream).await?;
        if head.starts_with("HTTP/1.1 101") {
            return Ok(Ok(stream));
        }
        Ok(Err(head.lines().next().unwrap_or_default().to_owned()))
    }

    /// Sends one plain HTTP request over the socket from `origin`; answers its status code.
    async fn http_status(
        &self,
        method: &str,
        path: &str,
        origin: &str,
        body: &str,
    ) -> TestResult<u16> {
        let host = self.d.addr().to_string();
        let mut stream = TcpStream::connect(self.d.addr()).await?;
        let req = format!(
            "{method} {path} HTTP/1.1\r\nHost: {host}\r\nOrigin: {origin}\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(req.as_bytes()).await?;
        let head = read_head(&mut stream).await?;
        let code = head.split_whitespace().nth(1).ok_or("no status")?;
        Ok(code.parse()?)
    }
}

async fn read_head(stream: &mut TcpStream) -> TestResult<String> {
    let mut head = Vec::new();
    let mut byte = [0_u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        let read = tokio::time::timeout(DEADLINE, stream.read(&mut byte)).await??;
        if read == 0 {
            return Err("the server closed during the response head".into());
        }
        head.push(byte[0]);
    }
    Ok(String::from_utf8(head)?)
}

/// The next stored event of a server frame, or `None` on close or after `idle` without one.
/// Frames that are no stored event (`seq` 0, such as the end of a replay) are skipped.
async fn next_event(stream: &mut TcpStream, idle: Duration) -> TestResult<Option<StoredEvent>> {
    loop {
        let mut head = [0_u8; 2];
        match tokio::time::timeout(idle, stream.read_exact(&mut head)).await {
            Err(_) => return Ok(None),
            Ok(read) => read?,
        };
        let len = match head[1] & 0x7f {
            126 => usize::from(stream.read_u16().await?),
            127 => usize::try_from(stream.read_u64().await?)?,
            n => usize::from(n),
        };
        let mut payload = vec![0_u8; len];
        stream.read_exact(&mut payload).await?;
        match head[0] & 0x0f {
            0x1 if serde_json::from_slice::<Value>(&payload)?["seq"] == 0 => {}
            0x1 => return Ok(Some(serde_json::from_slice(&payload)?)),
            0x8 => return Ok(None),
            _ => {}
        }
    }
}

/// Reads stored events until one satisfies `last` (kept), failing after [`DEADLINE`].
async fn read_until(
    stream: &mut TcpStream,
    last: impl Fn(&StoredEvent) -> bool,
) -> TestResult<Vec<StoredEvent>> {
    let mut seen = Vec::new();
    let end = tokio::time::Instant::now() + DEADLINE;
    loop {
        let left = end.saturating_duration_since(tokio::time::Instant::now());
        let Some(event) = next_event(stream, left).await? else {
            return Err(format!("the socket ended or idled before the event: {seen:?}").into());
        };
        let stop = last(&event);
        seen.push(event);
        if stop {
            return Ok(seen);
        }
    }
}

fn is_finished(e: &StoredEvent) -> bool {
    matches!(
        e.payload,
        EventPayload::Session(SessionEvent::SessionFinished { .. })
    )
}

fn is_turn_finished(e: &StoredEvent) -> bool {
    matches!(
        e.payload,
        EventPayload::Session(SessionEvent::TurnFinished { .. })
    )
}

fn severity_rank(v: &Value) -> Option<u8> {
    match v.as_str()? {
        "ok" => Some(0),
        "warning" => Some(1),
        "error" => Some(2),
        _ => None,
    }
}

/// The Diagnostics page's report (`GET /api/diagnostics`, `DiagnosticsReport`): every item
/// is one of the contract's checks with a severity and one sentence; an `ok` item carries no
/// remediation; Git and the data folder (named by its path) are checked, and so is each
/// detected CLI (named by its harness id); the overall status is the worst item; the
/// remediation steps are the distinct remediations, errors before warnings. A GET changes
/// nothing, so a second read answers the same.
#[tokio::test]
async fn diagnostics_report_names_each_prerequisite_and_its_fix() -> TestResult {
    let s = Setup::start().await?;
    let report = s.api(Method::GET, "/api/diagnostics", json!({})).await?;
    let checks = report["checks"].as_array().ok_or("no checks")?;
    assert!(!checks.is_empty(), "{report}");
    let known = ["git", "harness", "port", "data_dir", "server"];
    let mut worst = 0;
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    for item in checks {
        let id = item["id"].as_str().ok_or("no id")?;
        assert!(known.contains(&id), "{item}");
        let rank = severity_rank(&item["severity"]).ok_or("unknown severity")?;
        assert!(
            item["summary"]
                .as_str()
                .is_some_and(|t| !t.trim().is_empty()),
            "{item}"
        );
        let fix = item["remediation"].as_str();
        match (rank, fix) {
            (0, None) => {}
            (0, Some(_)) => return Err(format!("an ok item carries a fix: {item}").into()),
            (1, Some(fix)) => warnings.push(fix.to_owned()),
            (_, Some(fix)) => errors.push(fix.to_owned()),
            (_, None) => {}
        }
        worst = worst.max(rank);
    }
    assert_eq!(severity_rank(&report["overall"]), Some(worst), "{report}");
    let subject = |id: &str| -> Vec<&str> {
        (checks.iter())
            .filter(|c| c["id"] == id)
            .filter_map(|c| c["subject"].as_str())
            .collect()
    };
    assert!(checks.iter().any(|c| c["id"] == "git"), "{report}");
    assert_eq!(subject("data_dir"), [s.data.display().to_string().as_str()]);
    let harness = s.fixture["cli"]["harness_id"]
        .as_str()
        .ok_or("no harness")?;
    assert!(subject("harness").contains(&harness), "{report}");
    let mut distinct: Vec<String> = Vec::new();
    for fix in errors.into_iter().chain(warnings) {
        if !distinct.contains(&fix) {
            distinct.push(fix);
        }
    }
    let steps: Vec<String> = (report["remediation_steps"].as_array().into_iter().flatten())
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    assert_eq!(steps, distinct);
    let again = s.api(Method::GET, "/api/diagnostics", json!({})).await?;
    assert_eq!(again, report, "a GET changes nothing");
    s.d.shutdown().await;
    Ok(())
}

/// WebSocket reconnect replay without gaps: a session socket drops after the first step, the
/// session goes on, and a reconnect from the last sequence number seen delivers exactly the
/// rest. What both sockets delivered is the full replay, every number once and in order with
/// no number skipped.
#[tokio::test]
async fn session_socket_reconnect_replays_without_gaps() -> TestResult {
    let s = Setup::start().await?;
    std::fs::write(s.state.join("hold"), "")?;
    let session = s.launch("ws_replay").await?;
    let path = format!("/ws/sessions/{}", session.id);
    let app = s.d.origin();

    let mut live = s.ws_open(&path, &app).await??;
    let first = read_until(&mut live, is_turn_finished).await?;
    drop(live);
    let last = first.last().map(|e| e.seq).ok_or("nothing delivered")?;
    // The session goes on while no socket listens: its held step starts, then ends.
    let holding = s.state.join("holding");
    s.until("the held step running", || holding.exists())
        .await?;
    std::fs::remove_file(s.state.join("hold"))?;
    s.wait_status(&session, SessionStatus::Completed).await?;

    let mut again = s
        .ws_open(&format!("{path}?since_seq={last}"), &app)
        .await??;
    let rest = read_until(&mut again, is_finished).await?;
    drop(again);
    let mut full = s.ws_open(&format!("{path}?since_seq=0"), &app).await??;
    let whole = read_until(&mut full, is_finished).await?;

    let seqs = |events: &[StoredEvent]| events.iter().map(|e| e.seq).collect::<Vec<u64>>();
    let joined: Vec<u64> = seqs(&first).into_iter().chain(seqs(&rest)).collect();
    assert!(
        !rest.is_empty(),
        "events happened while the socket was gone"
    );
    assert_eq!(
        joined,
        seqs(&whole),
        "no gap and no repeat across the reconnect"
    );
    assert!(
        joined.windows(2).all(|w| w[1] == w[0] + 1),
        "contiguous sequence numbers: {joined:?}"
    );
    assert!(
        (whole.iter()).all(|e| e.session_id.as_ref() == Some(&session.id)),
        "only the session's events"
    );
    s.d.shutdown().await;
    Ok(())
}

/// The Origin boundary: a plain request and a socket upgrade from a foreign Origin are refused
/// (403) and change nothing, while the same from the app's own Origin are taken.
#[tokio::test]
async fn a_foreign_origin_is_refused_on_requests_and_sockets() -> TestResult {
    let s = Setup::start().await?;
    let app = s.d.origin();
    let ws = Path::new(&s.ws).display().to_string();
    let project = json!({"name": "Foreign", "description": "", "root_path": ws}).to_string();
    let refused = s
        .http_status("POST", "/api/projects", FOREIGN, &project)
        .await?;
    assert_eq!(refused, 403, "a foreign Origin cannot write");
    let listed = s.api(Method::GET, "/api/projects", json!({})).await?;
    assert_eq!(
        listed.as_array().map(Vec::len),
        Some(0),
        "nothing was made: {listed}"
    );
    assert_eq!(s.http_status("GET", "/api/health", FOREIGN, "").await?, 403);
    assert_eq!(s.http_status("GET", "/api/health", &app, "").await?, 200);

    let socket = s.ws_open("/ws/global", FOREIGN).await?;
    assert!(
        socket.as_ref().is_err_and(|line| line.contains(" 403")),
        "a foreign socket is refused: {:?}",
        socket.as_ref().err()
    );
    let own = s.ws_open("/ws/global", &app).await?;
    assert!(own.is_ok(), "the app's own socket opens: {:?}", own.err());
    s.d.shutdown().await;
    Ok(())
}

/// C9: `DiagnosticsReport::extensions` lists every installed plugin and language pack on both
/// `GET /api/diagnostics` and `doctor --json`, carries no path and no URL, and changes neither
/// `overall` nor `checks`.
#[tokio::test]
async fn diagnostics_and_doctor_list_installed_extensions_without_paths_or_urls() -> TestResult {
    let s = Setup::start().await?;
    let baseline: DiagnosticsReport =
        serde_json::from_value(s.api(Method::GET, "/api/diagnostics", json!({})).await?)?;
    assert_eq!(baseline.overall, DiagnosticSeverity::Ok);
    assert_eq!(
        baseline
            .extensions
            .as_ref()
            .map(|e| (e.plugins.len(), e.language_packs.len())),
        Some((0, 0))
    );

    // Two registered projects so per-project enablement and grant overrides can be counted.
    let ws_a = s.ws.join("proj-a");
    let ws_b = s.ws.join("proj-b");
    std::fs::create_dir_all(&ws_a)?;
    std::fs::create_dir_all(&ws_b)?;
    let proj_a = s
        .api(
            Method::POST,
            "/api/projects",
            json!({"name": "Proj A", "description": "", "root_path": ws_a}),
        )
        .await?;
    let proj_b = s
        .api(
            Method::POST,
            "/api/projects",
            json!({"name": "Proj B", "description": "", "root_path": ws_b}),
        )
        .await?;
    let proj_a_id = proj_a["id"].as_str().ok_or("no proj_a id")?.to_owned();
    let proj_b_id = proj_b["id"].as_str().ok_or("no proj_b id")?.to_owned();

    // Prepare two local-folder plugins from the fixture.
    let plugin_fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/plugins/fixture-notes");
    let raw_manifest = std::fs::read_to_string(plugin_fixture.join("prometheon-plugin.json"))?;
    let beta_dir = s.ws.join("ext-beta-lab");
    let alpha_dir = s.ws.join("ext-alpha-notes");
    for (dir, id, name, author, homepage, grants) in [
        (
            &beta_dir,
            "beta-lab",
            "Beta Lab",
            Some("Ada"),
            Some("https://example.invalid/beta-lab"),
            json!(["runs.start", "records.read", "definitions.propose"]),
        ),
        (
            &alpha_dir,
            "alpha-notes",
            "Alpha Notes",
            None,
            None,
            json!([]),
        ),
    ] {
        std::fs::create_dir_all(dir)?;
        let mut manifest: Value = serde_json::from_str(&raw_manifest)?;
        manifest["plugin_id"] = json!(id);
        manifest["name"] = json!(name);
        manifest["version"] = json!("1.0.0");
        match author {
            Some(a) => manifest["author"] = json!(a),
            None => {
                if let Some(obj) = manifest.as_object_mut() {
                    obj.remove("author");
                }
            }
        }
        if let Some(url) = homepage {
            manifest["homepage"] = json!(url);
        }
        manifest["permissions"]["uses_grants"] = grants;
        std::fs::write(dir.join("prometheon-plugin.json"), manifest.to_string())?;
        std::fs::copy(plugin_fixture.join("server.mjs"), dir.join("server.mjs"))?;
        let source = json!({ "kind": "local_folder", "path": dir });
        let preview = s
            .api(Method::POST, "/api/plugins/preview", source.clone())
            .await?;
        let install = json!({
            "source": source,
            "approved_review_hash": preview["review_hash"],
            "expected_pin": preview["pin"],
            "confirmed_notice_hash": preview["notice"]["notice_hash"],
        });
        s.api(Method::POST, "/api/plugins/install", install).await?;
    }

    // Turn beta-lab on for the app and on in Proj A (explicitly off in Proj B), grant runs.start
    // at app scope, and record per-project grant answers (one allow, one deny) on both projects.
    s.api(
        Method::PUT,
        "/api/plugins/beta-lab/enablement",
        json!({ "scope": { "kind": "app" }, "enabled": true }),
    )
    .await?;
    s.api(
        Method::PUT,
        "/api/plugins/beta-lab/enablement",
        json!({ "scope": { "kind": "project", "workspace": ws_a }, "enabled": true }),
    )
    .await?;
    s.api(
        Method::PUT,
        "/api/plugins/beta-lab/enablement",
        json!({ "scope": { "kind": "project", "workspace": ws_b }, "enabled": false }),
    )
    .await?;
    s.api(
        Method::PUT,
        "/api/plugins/beta-lab/grants",
        json!({
            "scope": { "kind": "app" },
            "grants": [{ "grant": "runs.start", "allowed": true }]
        }),
    )
    .await?;
    s.api(
        Method::PUT,
        "/api/plugins/beta-lab/grants",
        json!({
            "scope": { "kind": "project", "project_id": proj_a_id },
            "grants": [{ "grant": "records.read", "allowed": true }]
        }),
    )
    .await?;
    s.api(
        Method::PUT,
        "/api/plugins/beta-lab/grants",
        json!({
            "scope": { "kind": "project", "project_id": proj_b_id },
            "grants": [{ "grant": "runs.start", "allowed": false }]
        }),
    )
    .await?;

    // Mutate alpha-notes after install so its state becomes `needs_approval`.
    std::fs::write(alpha_dir.join("server.mjs"), "// drifted after install\n")?;

    // Install two language packs: `es` (compatible, active) and `pt-BR` (outdated, inactive).
    let es_fixture =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/languages/es");
    let es_source = json!({ "kind": "folder", "path": es_fixture });
    let es_preview = s
        .api(Method::POST, "/api/languages/preview", es_source.clone())
        .await?;
    s.api(
        Method::POST,
        "/api/languages",
        json!({
            "source": es_source,
            "confirmed_notice_hash": es_preview["notice"]["notice_hash"],
        }),
    )
    .await?;

    let pt_source = json!({
        "kind": "inline",
        "pack": {
            "manifest": {
                "schema_version": 1,
                "language": "pt-BR",
                "name": "Português (Brasil)",
                "version": "0.5.0",
                "author": "Community",
                "homepage": "https://example.invalid/pt-br",
                "core": { "min": "0.0.1", "max": "0.0.1" },
                "catalog": "catalog.json"
            },
            "catalog": {
                "diagnostics.rerun": "Executar novamente"
            }
        }
    });
    let pt_preview = s
        .api(Method::POST, "/api/languages/preview", pt_source.clone())
        .await?;
    s.api(
        Method::POST,
        "/api/languages",
        json!({
            "source": pt_source,
            "confirmed_notice_hash": pt_preview["notice"]["notice_hash"],
        }),
    )
    .await?;

    // Set active language to `es`.
    s.api(
        Method::PATCH,
        "/api/settings",
        json!({ "locale": { "language": "es" } }),
    )
    .await?;

    // Read GET /api/diagnostics twice: extensions are listed, GET is idempotent, and neither
    // overall nor checks changed despite a needs_approval plugin and an outdated pack.
    let api_report: DiagnosticsReport =
        serde_json::from_value(s.api(Method::GET, "/api/diagnostics", json!({})).await?)?;
    let api_again: DiagnosticsReport =
        serde_json::from_value(s.api(Method::GET, "/api/diagnostics", json!({})).await?)?;
    assert_eq!(api_again, api_report);
    assert_eq!(api_report.overall, baseline.overall);
    assert_eq!(api_report.checks, baseline.checks);
    assert_eq!(api_report.remediation_steps, baseline.remediation_steps);

    let ext = api_report.extensions.as_ref().ok_or("missing extensions")?;
    assert_eq!(ext.plugins.len(), 2);
    assert_eq!(ext.plugins[0].plugin_id, PluginId::new("alpha-notes"));
    assert_eq!(ext.plugins[0].name, "Alpha Notes");
    assert_eq!(ext.plugins[0].version, "1.0.0");
    assert_eq!(ext.plugins[0].author, None);
    assert_eq!(ext.plugins[0].source, LibrarySourceKind::LocalFolder);
    assert_eq!(ext.plugins[0].state, PluginState::NeedsApproval);
    assert!(!ext.plugins[0].app_enabled);
    assert_eq!(ext.plugins[0].projects_enabled, 0);
    assert!(ext.plugins[0].requested_grants.is_empty());
    assert!(ext.plugins[0].granted.is_empty());
    assert_eq!(ext.plugins[0].projects_with_own_grants, Some(0));

    assert_eq!(ext.plugins[1].plugin_id, PluginId::new("beta-lab"));
    assert_eq!(ext.plugins[1].name, "Beta Lab");
    assert_eq!(ext.plugins[1].version, "1.0.0");
    assert_eq!(ext.plugins[1].author.as_deref(), Some("Ada"));
    assert_eq!(ext.plugins[1].source, LibrarySourceKind::LocalFolder);
    assert_eq!(ext.plugins[1].state, PluginState::On);
    assert!(ext.plugins[1].app_enabled);
    assert_eq!(ext.plugins[1].projects_enabled, 1);
    assert_eq!(
        ext.plugins[1].requested_grants,
        [
            PluginHostGrant::RunsStart,
            PluginHostGrant::RecordsRead,
            PluginHostGrant::DefinitionsPropose,
        ]
    );
    assert_eq!(ext.plugins[1].granted, [PluginHostGrant::RunsStart]);
    assert_eq!(ext.plugins[1].projects_with_own_grants, Some(2));

    assert_eq!(ext.language_packs.len(), 2);
    assert_eq!(ext.language_packs[0].language, LanguageTag::new("es"));
    assert_eq!(
        ext.language_packs[0].compatibility,
        ExtensionCompatibility::Compatible
    );
    assert!(ext.language_packs[0].translated > 0);
    assert!(ext.language_packs[0].english_keys >= ext.language_packs[0].translated);
    assert!(ext.language_packs[0].active);

    assert_eq!(ext.language_packs[1].language, LanguageTag::new("pt-BR"));
    assert!(matches!(
        ext.language_packs[1].compatibility,
        ExtensionCompatibility::Outdated { .. }
    ));
    assert_eq!(ext.language_packs[1].translated, 1);
    assert!(!ext.language_packs[1].active);

    // No path and no URL anywhere inside `extensions`.
    let serialized = serde_json::to_string(ext)?;
    for forbidden in [
        s.data.display().to_string(),
        s.ws.display().to_string(),
        beta_dir.display().to_string(),
        alpha_dir.display().to_string(),
        "http://".to_owned(),
        "https://".to_owned(),
        "example.invalid".to_owned(),
    ] {
        assert!(
            !serialized.contains(&forbidden),
            "extensions leaked '{forbidden}': {serialized}"
        );
    }

    // `doctor --json` carries the exact same extensions list.
    let (doctor_json, _healthy) = flow_daemon::cli::doctor(&s.data, "127.0.0.1", 0, true).await;
    let doctor_report: DiagnosticsReport = serde_json::from_str(&doctor_json)?;
    assert_eq!(doctor_report.extensions, api_report.extensions);

    s.d.shutdown().await;
    Ok(())
}
