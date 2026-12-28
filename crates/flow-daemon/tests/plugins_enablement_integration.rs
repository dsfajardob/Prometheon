#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Plugin enablement in runs (PLUGON-02, D-076): an installed plugin that is off changes nothing
//! a fake CLI receives, a plugin runs only where a layer turns it on and its files are the
//! approved ones, and no GET of the plugin routes writes a file. Fake CLIs only.

mod support;

use std::{
    collections::BTreeSet,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentId, AgentToolName, EdgeKind, FlowEdge, FlowGraph, FlowId, FlowNode, LibrarySourceId,
    NodeId, NodeKind, NodePosition, OutputContract, OutputKind, PluginId, PluginRunKind, PortId,
    RunId, ToolGrantSet, WorkspacePaths, default_ports_for_kind, ports,
    session_runtime::InvocationKind,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, ToolContext,
    plugin_context::{SavedPluginLayers, plugin_still_allowed},
    plugin_modules::test_module::{MODULE_ID, TOOL},
    run_manager::RunLaunch,
    start_daemon_with_detector,
};
use flow_harnesses::HostCliProviderDetector;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
const ID: &str = "fixture-notes";

struct Env {
    tmp: TempDir,
    d: RunningDaemon,
}

impl Env {
    /// A daemon whose only CLI is a `claude` shim recording, per node, its arguments, the MCP
    /// config it was given (also as `rec.<node>.mcp`), its stdin and its environment (also as
    /// `rec.<node>.env`), then running the fake CLI. While `rec.<node>.hold` exists it writes
    /// `rec.<node>.started` and waits for `rec.<node>.go` before it answers.
    async fn boot() -> TestResult<Self> {
        let tmp = TempDir::new()?;
        let bin = tmp.path().join("bin");
        std::fs::create_dir_all(&bin)?;
        let fake = std::fs::canonicalize(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/fake-cli-provider.mjs"),
        )?;
        let (fake, rec) = (fake.display(), tmp.path().join("rec").display().to_string());
        std::fs::write(
            bin.join("claude"),
            format!(
                "#!/usr/bin/env sh\nif [ -z \"$FLOW_NODE_ID\" ]; then exec node '{fake}' --provider claude \"$@\"; fi\n\
                 r='{rec}.'\"$FLOW_NODE_ID\"; prev=''; for a in \"$@\"; do echo \"ARG $a\" >> \"$r\"; \
                 if [ \"$prev\" = --mcp-config ]; then cat \"$a\" >> \"$r\"; cp \"$a\" \"$r.mcp\"; fi; prev=\"$a\"; done\n\
                 env | sort >> \"$r\"; env > \"$r.env\"; cat > \"$r.in\"; cat \"$r.in\" >> \"$r\"\n\
                 if [ -e \"$r.hold\" ]; then : > \"$r.started\"; while [ ! -e \"$r.go\" ]; do sleep 0.05; done; fi\n\
                 exec node '{fake}' --provider claude \"$@\" < \"$r.in\"\n"
            ),
        )?;
        std::fs::set_permissions(bin.join("claude"), std::fs::Permissions::from_mode(0o755))?;
        let det = HostCliProviderDetector::with_options(Some(vec![bin]), Duration::from_secs(2));
        let config = DaemonConfig {
            data_dir: tmp.path().join("data"),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        };
        let d = start_daemon_with_detector(support::accepted(config), Arc::new(det)).await?;
        Ok(Self { tmp, d })
    }

    async fn call(
        &self,
        m: Method,
        uri: &str,
        body: Option<Value>,
    ) -> TestResult<(StatusCode, Value)> {
        let req = Request::builder()
            .method(m)
            .uri(uri)
            .header(header::HOST, self.d.addr().to_string())
            .header(header::ORIGIN, self.d.origin())
            .header(header::CONTENT_TYPE, "application/json");
        let body = body.map_or_else(Body::empty, |b| Body::from(b.to_string()));
        let resp = self.d.router().oneshot(req.body(body)?).await?;
        let status = resp.status();
        let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
        Ok((
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        ))
    }

    /// Writes the fixture plugin (one MCP server, an integer and a permission setting) to `dir`.
    fn write_package(dir: &Path) -> TestResult {
        let src = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/plugins")
            .join(ID);
        std::fs::create_dir_all(dir)?;
        let mut m: Value = serde_json::from_str(&std::fs::read_to_string(
            src.join("prometheon-plugin.json"),
        )?)?;
        m["settings_schema"] = json!([
            { "key": "limit", "label": "Limit", "field_type": "integer", "default_value": 5, "min": 1, "max": 9 },
            { "key": "write", "label": "Write", "field_type": "boolean", "default_value": false, "permission": true }
        ]);
        std::fs::write(dir.join("prometheon-plugin.json"), m.to_string())?;
        std::fs::copy(src.join("server.mjs"), dir.join("server.mjs"))?;
        Ok(())
    }

    /// Installs the plugin from `source` with the reviewed hash and pin, off.
    async fn install_source(&self, source: Value) -> TestResult {
        let (_, shown) = self
            .call(Method::POST, "/api/plugins/preview", Some(source.clone()))
            .await?;
        let req = json!({ "source": source, "approved_review_hash": shown["review_hash"], "expected_pin": shown["pin"],
            "confirmed_notice_hash": shown["notice"]["notice_hash"] });
        let (status, body) = self
            .call(Method::POST, "/api/plugins/install", Some(req))
            .await?;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        Ok(())
    }

    /// Installs the fixture plugin from the local folder `dir`, off.
    async fn install(&self, dir: &Path) -> TestResult {
        Self::write_package(dir)?;
        self.install_source(json!({ "kind": "local_folder", "path": dir }))
            .await
    }

    async fn enable(&self, id: &str, scope: Value) -> TestResult<(StatusCode, Value)> {
        let body = json!({ "scope": scope, "enabled": true });
        let uri = format!("/api/plugins/{id}/enablement");
        self.call(Method::PUT, &uri, Some(body)).await
    }

    /// A project folder (a Git repository when `git`) and its canonical path.
    async fn project(&self, name: &str, is_git: bool) -> TestResult<PathBuf> {
        let ws = self.tmp.path().join(name);
        std::fs::create_dir_all(&ws)?;
        let ws = std::fs::canonicalize(ws)?;
        if is_git {
            std::fs::write(ws.join("README.md"), "x\n")?;
            for args in [
                &["init", "-b", "main"][..],
                &["add", "."],
                &["commit", "-m", "init"],
            ] {
                git(&ws, args)?;
            }
        }
        let body = json!({ "name": name, "description": "", "root_path": ws });
        let (status, body) = self.call(Method::POST, "/api/projects", Some(body)).await?;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        Ok(ws)
    }

    async fn agent(&self, name: &str) -> TestResult<String> {
        let agent = json!({ "project_id": null, "name": name, "role": "Worker", "avatar_cas_hash": null,
            "runtime": { "runtime_kind": "cli_harness", "provider": "ClaudeCode", "model": "claude-sonnet-4-6",
                "effort": null, "system_prompt": "You build things.", "main_prompt": "Do the task.",
                "tools": { "read": true, "edit": true, "shell": false, "web": false, "library_item_ids": [] } },
            "output_contract": { "kind": "any" },
            "budgets": { "timeout_secs": 30, "max_turns": null, "max_consults": null } });
        let (status, body) = self.call(Method::POST, "/api/agents", Some(agent)).await?;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        Ok(body["id"].as_str().unwrap_or_default().to_owned())
    }

    /// Runs one agent node per `(node, agent)` from Start in `ws`; returns the run id and what
    /// each node's CLI received, with the run id replaced by `RUN`.
    async fn run(&self, ws: &Path, nodes: &[(&str, &str)]) -> TestResult<(RunId, Vec<String>)> {
        let run = self.start(ws, nodes, false).await?;
        self.finish(&run, nodes).await
    }

    /// Starts one agent node per `(node, agent)` in `ws`: each from Start, or when `chain` one
    /// after another (each node's text is the next one's prompt).
    async fn start(&self, ws: &Path, nodes: &[(&str, &str)], chain: bool) -> TestResult<RunId> {
        let node = |id: &str, kind: NodeKind| {
            let (inputs, outputs) = default_ports_for_kind(&kind);
            let (id, label) = (NodeId::from(id), id.to_owned());
            let position = NodePosition::default();
            FlowNode {
                id,
                label,
                position,
                kind,
                inputs,
                outputs,
                ui_meta: None,
            }
        };
        let mut graph = vec![node("start", NodeKind::Start {})];
        let mut edges = Vec::new();
        let mut prev: Option<&str> = None;
        for (id, agent) in nodes {
            let kind = NodeKind::Agent {
                agent_id: Some(AgentId::new(*agent)),
                overrides: None,
                output_globs: Vec::new(),
                required_output: Some(OutputKind::Text),
            };
            graph.push(node(id, kind));
            let (source, port) = match prev.filter(|_| chain) {
                Some(p) => (p, ports::HARNESS_OUT_TEXT),
                None => ("start", ports::START_OUT),
            };
            prev = Some(id);
            edges.push(FlowEdge {
                id: format!("e_{id}"),
                source_node: NodeId::from(source),
                source_port: PortId::from(port),
                target_node: NodeId::from(*id),
                target_port: PortId::from(ports::HARNESS_IN_PROMPT),
                kind: EdgeKind::Forward,
                interaction: None,
                when: None,
                is_default: None,
                fan_out: None,
                handoff_mode: None,
            });
        }
        let (id, name) = (FlowId::from("flw_plugins"), "P".to_owned());
        let flow = FlowGraph {
            id,
            name,
            description: String::new(),
            nodes: graph,
            edges,
            ui_meta: None,
        };
        let launch = RunLaunch::Graph {
            flow,
            workspace_root: Some(ws.to_path_buf()),
            session: None,
        };
        let started = (self.d.state().run_manager.start_run(launch).await)
            .map_err(|e| format!("start_run: {e:?}"))?;
        Ok(started.run_id)
    }

    /// Waits (at most 30 s) for the run to end; returns its body and its status.
    async fn ended(&self, run_id: &RunId) -> TestResult<(Value, String)> {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let (_, body) = self
                .call(Method::GET, &format!("/api/runs/{run_id}"), None)
                .await?;
            let status = body
                .pointer("/summary/status")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            if !matches!(status.as_str(), "Queued" | "Running") || Instant::now() >= deadline {
                return Ok((body, status));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Waits for the run to succeed; returns what each node's CLI received.
    async fn finish(
        &self,
        run_id: &RunId,
        nodes: &[(&str, &str)],
    ) -> TestResult<(RunId, Vec<String>)> {
        let (body, status) = self.ended(run_id).await?;
        assert_eq!(status, "Succeeded", "{body}");
        let mut got = Vec::new();
        for (node, _) in nodes {
            let rec = self.tmp.path().join(format!("rec.{node}"));
            got.push(std::fs::read_to_string(&rec)?.replace(run_id.as_str(), "RUN"));
            std::fs::remove_file(rec)?;
        }
        Ok((run_id.clone(), got))
    }

    /// A shim file `rec.<node>.<what>`.
    fn rec(&self, node: &str, what: &str) -> PathBuf {
        self.tmp.path().join(format!("rec.{node}.{what}"))
    }

    /// Waits until the held node's CLI has started.
    async fn wait_started(&self, node: &str) -> TestResult {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !self.rec(node, "started").exists() {
            if Instant::now() > deadline {
                return Err(format!("{node} never started").into());
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        Ok(())
    }

    /// Writes the echo fixture plugin as `ID` to `dir`: its tools (`echo`, `env`, ...), the test
    /// host module, an action and a context provider over `env`, and `CARGO_MANIFEST_DIR` (a
    /// harmless variable cargo sets for tests) as the one variable it may read.
    fn write_echo_package(dir: &Path) -> TestResult {
        let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins");
        std::fs::create_dir_all(dir)?;
        let mut m: Value = serde_json::from_str(&std::fs::read_to_string(
            src.join("echo-plugin/prometheon-plugin.json"),
        )?)?;
        m["plugin_id"] = json!(ID);
        m["env_names"] = json!([]);
        m["permissions"] = json!({ "reads_env": ["CARGO_MANIFEST_DIR"] });
        m["host_module"] = json!(MODULE_ID);
        m["contributes"] = json!({
            "actions": [{ "id": "env", "label": "Env", "tool": "env" }],
            "context_providers": [{ "id": "env", "label": "Env", "tool": "env" }],
        });
        std::fs::write(dir.join("prometheon-plugin.json"), m.to_string())?;
        std::fs::copy(src.join("echo-plugin/server.mjs"), dir.join("server.mjs"))?;
        Ok(())
    }

    /// A helper ticket for a live run's node, as its CLI would get one.
    fn ticket(&self, run: &RunId, node: &str, ws: &Path) -> String {
        let ctx = ToolContext {
            invocation_id: format!("inv_{run}_{node}"),
            run_id: run.clone(),
            node_id: NodeId::from(node),
            kind: InvocationKind::Work,
            session_id: None,
            turn_id: None,
            card_id: None,
            workspace_root: ws.to_path_buf(),
            working_dir: ws.to_path_buf(),
            asset_worker: None,
            grants: ToolGrantSet::default(),
            output_contract: OutputContract::Any,
        };
        let tools = &self.d.state().tool_service;
        tools
            .issue(ctx, Duration::from_secs(60))
            .expose()
            .to_owned()
    }

    /// One helper `tools/call` with `ticket`: the plugin's `tool`, or the host module's tool.
    async fn tool_call(&self, ticket: &str, plugin_tool: Option<&str>) -> TestResult<Value> {
        let params = match plugin_tool {
            Some(tool) => json!({ "name": AgentToolName::PluginTool,
                "arguments": { "plugin_id": ID, "tool": tool, "arguments": {} } }),
            None => json!({ "name": TOOL, "arguments": { "x": 1 } }),
        };
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": params });
        let req = Request::builder()
            .method(Method::POST)
            .uri("/mcp")
            .header(header::HOST, self.d.addr().to_string())
            .header(header::ORIGIN, self.d.origin())
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {ticket}"));
        let resp = (self.d.router())
            .oneshot(req.body(Body::from(body.to_string()))?)
            .await?;
        let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
        Ok(serde_json::from_slice(&bytes)?)
    }
}

fn git(dir: &Path, args: &[&str]) -> TestResult {
    let id = [
        "-c",
        "user.name=T",
        "-c",
        "user.email=t@t.local",
        "-c",
        "commit.gpgsign=false",
    ];
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(id)
        .args(args)
        .output()?;
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(())
}

/// Every entry under `dir` with its size and modification time.
fn files_under(dir: &Path) -> BTreeSet<(PathBuf, u64, Option<SystemTime>)> {
    let mut out = BTreeSet::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let meta = e.metadata().ok();
        let (len, modified) = (
            meta.as_ref().map_or(0, |m| m.len()),
            meta.and_then(|m| m.modified().ok()),
        );
        out.insert((e.path(), len, modified));
        if e.path().is_dir() {
            out.extend(files_under(&e.path()));
        }
    }
    out
}

#[tokio::test]
async fn an_installed_plugin_that_is_off_costs_nothing_and_a_get_writes_nothing() -> TestResult {
    let e = Env::boot().await?;
    let (ws, agent) = (e.project("ws", false).await?, e.agent("Worker").await?);
    let (_, before) = e.run(&ws, &[("work", &agent)]).await?;
    e.install(&e.tmp.path().join("plugin")).await?;

    let snapshot = || (files_under(&e.tmp.path().join("data")), files_under(&ws));
    let files = snapshot();
    let (status, body) = e.call(Method::GET, "/api/plugins", None).await?;
    assert_eq!(
        (status, body["installed"][0]["state"].as_str()),
        (StatusCode::OK, Some("off"))
    );
    assert_eq!(snapshot(), files, "a GET wrote a file");

    let (_, after) = e.run(&ws, &[("work", &agent)]).await?;
    assert_eq!(
        after, before,
        "an off plugin changed the command line, prompt or environment"
    );
    assert!(!after[0].contains("server.mjs") && !after[0].contains("PROMETHEON_"));
    let data = WorkspacePaths::of(&ws)
        .plugin_data_dir(ID)
        .ok_or("data dir")?;
    assert!(!data.exists() && !data.parent().ok_or("parent")?.exists());
    e.d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn app_settings_saved_through_put_come_back_in_the_list() -> TestResult {
    let e = Env::boot().await?;
    e.install(&e.tmp.path().join("plugin")).await?;
    let (_, before) = e.call(Method::GET, "/api/plugins", None).await?;
    assert!(before["installed"][0].get("app_settings").is_none());
    let body = json!({ "scope": { "kind": "app" }, "settings": { "limit": 7, "write": true } });
    let uri = format!("/api/plugins/{ID}/settings");
    assert_eq!(
        e.call(Method::PUT, &uri, Some(body)).await?.0,
        StatusCode::NO_CONTENT
    );
    let (_, after) = e.call(Method::GET, "/api/plugins", None).await?;
    assert_eq!(
        after["installed"][0]["app_settings"],
        json!({ "limit": 7, "write": true })
    );
    e.d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_plugin_runs_where_it_is_on_in_the_node_worktree_and_never_after_its_files_change()
-> TestResult {
    let e = Env::boot().await?;
    let (on_ws, off_ws) = (e.project("on", true).await?, e.project("off", false).await?);
    let (kept, dropped) = (e.agent("Kept").await?, e.agent("Dropped").await?);
    let plugin = e.tmp.path().join("plugin");
    e.install(&plugin).await?;

    // Settings: checked against the schema and the secret scan, by both routes.
    let project = json!({ "kind": "project", "workspace": on_ws });
    let put = |s: Value| json!({ "scope": project, "settings": s });
    let uri = format!("/api/plugins/{ID}/settings");
    for (body, want) in [
        (
            put(json!({ "limit": 70 })),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (put(json!({ "other": 1 })), StatusCode::UNPROCESSABLE_ENTITY),
        (
            put(json!({ "limit": "sk-proj-secret1234567890abcdef" })),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (put(json!({ "limit": 7 })), StatusCode::NO_CONTENT),
    ] {
        assert_eq!(e.call(Method::PUT, &uri, Some(body)).await?.0, want);
    }
    let legacy = json!({ "settings": { "limit": 70 } });
    let legacy_uri = format!("/api/library/plugins/{ID}/settings");
    assert_eq!(
        e.call(Method::PUT, &legacy_uri, Some(legacy)).await?.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );

    // An imported agent file that asks for the plugin, with its permission setting on.
    let (_, mut file) = e
        .call(Method::GET, &format!("/api/agents/{kept}/export"), None)
        .await?;
    file["agent_id"] = json!("agt_imported");
    file["name"] = json!("Imported");
    file["plugins"] = json!({ ID: { "enabled": true, "settings": { "write": true } } });
    let (status, body) = e
        .call(Method::POST, "/api/agents/import", Some(file))
        .await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let imported = "agt_imported";

    // On for one project; there off for every agent ("__all__") but two.
    assert_eq!(
        e.enable(ID, project.clone()).await?.0,
        StatusCode::NO_CONTENT
    );
    let settings = WorkspacePaths::of(&on_ws).settings_file;
    let mut ps: Value = serde_json::from_str(&std::fs::read_to_string(&settings)?)?;
    let on = json!({ "plugins": { ID: { "enabled": true } } });
    ps["agent_overrides"] = json!([
        { "agent_id": "__all__", "changes": { "plugins": { ID: { "enabled": false } } } },
        { "agent_id": kept, "changes": on }, { "agent_id": imported, "changes": on }
    ]);
    // The project holds HOME back: a plugin's server never brings it back as a kept name.
    ps["environment"] = json!({ "hold_back": ["HOME"] });
    std::fs::write(&settings, ps.to_string())?;

    let nodes = [
        ("kept", kept.as_str()),
        ("dropped", dropped.as_str()),
        ("imported", imported),
    ];
    let (run_id, got) = e.run(&on_ws, &nodes).await?;
    let tree = WorkspacePaths::of(&on_ws)
        .run_worktree(&run_id, &NodeId::from("kept"))
        .ok_or("worktree")?;
    let data = WorkspacePaths::of(&on_ws)
        .plugin_data_dir(ID)
        .ok_or("data dir")?;
    let tree = tree.display().to_string().replace(run_id.as_str(), "RUN");
    for line in [
        format!("PROMETHEON_WORKSPACE_ROOT={tree}"),
        format!("PROMETHEON_PLUGIN_DATA_DIR={}", data.display()),
        r#"PROMETHEON_PLUGIN_SETTINGS_JSON={"limit":7,"write":false}"#.to_owned(),
    ] {
        assert!(
            got[0].lines().any(|l| l == line),
            "missing {line}: {}",
            got[0]
        );
    }
    assert!(
        got[0].contains("server.mjs") && !got[1].contains("server.mjs"),
        "{got:?}"
    );
    let home = |rec: &String| rec.lines().any(|l| l.starts_with("HOME="));
    assert!(!got.iter().any(home), "HOME reached a CLI: {got:?}");
    // The agent file's permission setting is kept at its safe value.
    let safe = r#"PROMETHEON_PLUGIN_SETTINGS_JSON={"limit":7,"write":false}"#;
    assert!(got[2].lines().any(|l| l == safe), "{}", got[2]);

    // Off for the app and this project: neither a user agent nor the imported file turns it on.
    let (_, other) = e
        .run(&off_ws, &[("kept", &kept), ("imported", imported)])
        .await?;
    assert!(other.iter().all(|r| !r.contains("server.mjs")), "{other:?}");

    // A settings file that cannot be read refuses the run before anything starts, even with the
    // plugin on for the app: no CLI call, so no plugin server (only the CLI starts it). The
    // error names the file and holds none of its text.
    assert_eq!(
        e.enable(ID, json!({ "kind": "app" })).await?.0,
        StatusCode::NO_CONTENT
    );
    let saved = std::fs::read_to_string(&settings)?;
    std::fs::write(&settings, "{ not json")?;
    let refused = e.start(&on_ws, &[("dropped", &dropped)], false).await?;
    let (body, status) = e.ended(&refused).await?;
    assert_eq!(status, "Failed", "{body}");
    let node = (body["nodes"].as_array().into_iter().flatten()).find(|n| n["node_id"] == "dropped");
    let error = node.and_then(|n| n["error"].as_str()).unwrap_or_default();
    let named = format!(
        "{} could not be read (it is not valid JSON",
        settings.display()
    );
    let said = error.contains(&named) && error.contains("Fix or remove it; it is left as it is.");
    assert!(said && !error.contains("not json"), "{error}");
    assert!(!e.tmp.path().join("rec.dropped").exists(), "a CLI started");
    std::fs::write(&settings, saved)?;
    let off = json!({ "scope": { "kind": "app" }, "enabled": false });
    let enablement = format!("/api/plugins/{ID}/enablement");
    assert_eq!(
        e.call(Method::PUT, &enablement, Some(off)).await?.0,
        StatusCode::NO_CONTENT
    );

    // Files changed after approval: listed as needing approval and never injected.
    std::fs::write(plugin.join("server.mjs"), "// changed\n")?;
    let (_, drifted) = e.run(&on_ws, &[("kept", &kept)]).await?;
    assert!(
        !drifted[0].contains("server.mjs"),
        "drifted plugin injected: {}",
        drifted[0]
    );
    e.d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_git_plugin_runs_only_from_a_git_copy_and_cannot_be_turned_on_when_changed() -> TestResult
{
    let e = Env::boot().await?;
    let (cloned, bare) = (
        e.project("cloned", false).await?,
        e.project("bare", false).await?,
    );
    let agent = e.agent("Worker").await?;
    let work = e.tmp.path().join("work");
    Env::write_package(&work)?;
    for args in [
        &["init", "-b", "main"][..],
        &["add", "."],
        &["commit", "-m", "v1"],
    ] {
        git(&work, args)?;
    }
    git(e.tmp.path(), &["clone", "--bare", "work", "plugin.git"])?;
    let url = format!("file://{}", e.tmp.path().join("plugin.git").display());
    e.install_source(json!({ "kind": "git", "url": url }))
        .await?;
    // No workspace has fetched it yet: it can be turned on for the app, which makes its copy in
    // every project that inherits it.
    assert_eq!(
        e.enable(ID, json!({ "kind": "app" })).await?.0,
        StatusCode::NO_CONTENT
    );

    let copy =
        |ws: &Path| WorkspacePaths::of(ws).library_source_dir(&format!("src_plugin_{ID}").into());
    let (git_copy, plain) = (copy(&cloned).ok_or("dir")?, copy(&bare).ok_or("dir")?);
    assert!(git_copy.join(".git").is_dir() && plain.join(".git").is_dir());
    // One project's copy replaced by a plain folder of the same files.
    std::fs::remove_dir_all(&plain)?;
    Env::write_package(&plain)?;

    let (_, listed) = e.call(Method::GET, "/api/plugins", None).await?;
    let entry = &listed["installed"][0];
    assert_eq!(
        (entry["state"].as_str(), entry["state_reason"].as_str()),
        (Some("needs_approval"), Some("files changed since approved"))
    );
    let project = |ws: &Path| json!({ "kind": "project", "workspace": ws });
    for (id, scope, status, refusal) in [
        (
            ID,
            json!({ "kind": "app" }),
            StatusCode::CONFLICT,
            Some("not_approved"),
        ),
        (
            ID,
            project(&bare),
            StatusCode::CONFLICT,
            Some("not_approved"),
        ),
        (ID, project(&cloned), StatusCode::NO_CONTENT, None),
        (
            "not-installed",
            json!({ "kind": "app" }),
            StatusCode::NOT_FOUND,
            None,
        ),
        (
            "bad$id",
            json!({ "kind": "app" }),
            StatusCode::UNPROCESSABLE_ENTITY,
            None,
        ),
    ] {
        let (got, body) = e.enable(id, scope).await?;
        assert_eq!(
            (
                got,
                body.pointer("/plugin_refusal/code").and_then(Value::as_str)
            ),
            (status, refusal),
            "{id} {body}"
        );
    }

    let (_, from_git) = e.run(&cloned, &[("work", &agent)]).await?;
    assert!(from_git[0].contains("server.mjs"), "{}", from_git[0]);
    let (_, from_plain) = e.run(&bare, &[("work", &agent)]).await?;
    assert!(!from_plain[0].contains("server.mjs"), "{}", from_plain[0]);
    e.d.shutdown().await;
    Ok(())
}

/// The output of a Git command in `dir`.
fn git_out(dir: &Path, args: &[&str]) -> TestResult<String> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output()?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// Commits `version` of the fixture plugin in `work` and pushes it to the bare `remote`.
fn publish(work: &Path, remote: &Path, version: &str) -> TestResult {
    let file = work.join("prometheon-plugin.json");
    let mut m: Value = serde_json::from_str(&std::fs::read_to_string(&file)?)?;
    m["version"] = json!(version);
    std::fs::write(&file, m.to_string())?;
    git(work, &["commit", "-am", version])?;
    git(work, &["push", &remote.to_string_lossy(), "main"])
}

#[tokio::test]
async fn a_git_plugin_turned_on_for_a_project_is_fetched_there_and_stays_effective_through_update_and_roll_back()
-> TestResult {
    let e = Env::boot().await?;
    let (ws, agent) = (e.project("ws", false).await?, e.agent("Worker").await?);
    let (work, remote) = (e.tmp.path().join("work"), e.tmp.path().join("plugin.git"));
    Env::write_package(&work)?;
    for args in [
        &["init", "-b", "main"][..],
        &["add", "."],
        &["commit", "-m", "v1"],
    ] {
        git(&work, args)?;
    }
    git(e.tmp.path(), &["clone", "--bare", "work", "plugin.git"])?;
    let url = format!("file://{}", remote.display());
    e.install_source(json!({ "kind": "git", "url": url }))
        .await?;
    let copy = WorkspacePaths::of(&ws)
        .library_source_dir(&format!("src_plugin_{ID}").into())
        .ok_or("dir")?;
    assert!(!copy.exists());

    // Turned on for the project: its files are fetched there, and a run uses them.
    let project = json!({ "kind": "project", "workspace": ws });
    let (status, body) = e.enable(ID, project).await?;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(
        git_out(&copy, &["rev-parse", "HEAD"])?,
        git_out(&work, &["rev-parse", "HEAD"])?
    );
    let (_, got) = e.run(&ws, &[("work", &agent)]).await?;
    assert!(got[0].contains("server.mjs"), "{}", got[0]);

    // An update moves the project's copy to the new pin, and a roll back moves it back.
    publish(&work, &remote, "2.0.0")?;
    let update = format!("/api/plugins/{ID}/update");
    let (_, diff) = e
        .call(Method::POST, &update, Some(json!({ "apply": false })))
        .await?;
    let approve = json!({ "apply": true, "approved_review_hash": diff["review_hash"], "expected_pin": diff["to_pin"],
        "confirmed_notice_hash": diff["notice"]["notice_hash"] });
    let (status, applied) = e.call(Method::POST, &update, Some(approve)).await?;
    assert_eq!(status, StatusCode::OK, "{applied}");
    assert!(applied.get("copy_failures").is_none(), "{applied}");
    let version = || -> TestResult<Value> {
        let m: Value = serde_json::from_str(&std::fs::read_to_string(
            copy.join("prometheon-plugin.json"),
        )?)?;
        Ok(m["version"].clone())
    };
    assert_eq!(version()?, json!("2.0.0"));
    let (_, got) = e.run(&ws, &[("work", &agent)]).await?;
    assert!(
        got[0].contains("server.mjs"),
        "after the update: {}",
        got[0]
    );

    // The roll back moves the copy back too, and 1.0.0's notice, confirmed at install, holds
    // again: no new confirmation, and a run uses it.
    let rollback = format!("/api/plugins/{ID}/rollback");
    let (status, back) = e.call(Method::POST, &rollback, None).await?;
    assert_eq!(status, StatusCode::OK, "{back}");
    assert_ne!(back["state"], "needs_approval", "{back}");
    assert_eq!(version()?, json!("1.0.0"));
    let (_, got) = e.run(&ws, &[("work", &agent)]).await?;
    assert!(
        got[0].contains("server.mjs"),
        "after the roll back: {}",
        got[0]
    );
    e.d.shutdown().await;
    Ok(())
}

/// Whether a helper reply is a refusal in words.
fn refused_call(b: &Value) -> bool {
    b["result"]["isError"] == json!(true)
        && b["result"]["structuredContent"]["result"] == json!("refused")
}

#[tokio::test]
async fn a_plugin_turned_off_mid_run_is_refused_at_the_next_call_and_launch() -> TestResult {
    let e = Env::boot().await?;
    let agent = e.agent("Worker").await?;
    let pkg = e.tmp.path().join("plugin");
    Env::write_echo_package(&pkg)?;
    e.install_source(json!({ "kind": "local_folder", "path": pkg }))
        .await?;
    let (status, body) = e.enable(ID, json!({ "kind": "app" })).await?;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let nodes = [("a", agent.as_str()), ("b", agent.as_str())];

    // Turned off for the project while step a runs: the helper call and the module tool call
    // after it are refused, and step b starts without the plugin's server.
    let ws = e.project("off", false).await?;
    std::fs::write(e.rec("a", "hold"), "")?;
    let run = e.start(&ws, &nodes, true).await?;
    e.wait_started("a").await?;
    let ticket = e.ticket(&run, "a", &ws);
    let echo = e.tool_call(&ticket, Some("echo")).await?;
    let module = e.tool_call(&ticket, None).await?;
    assert!(
        !refused_call(&echo) && !refused_call(&module),
        "{echo} {module}"
    );
    let off = json!({ "scope": { "kind": "project", "workspace": ws }, "enabled": false });
    let enablement = format!("/api/plugins/{ID}/enablement");
    let (status, body) = e.call(Method::PUT, &enablement, Some(off)).await?;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let echo = e.tool_call(&ticket, Some("echo")).await?;
    let module = e.tool_call(&ticket, None).await?;
    assert!(
        refused_call(&echo) && refused_call(&module),
        "{echo} {module}"
    );
    std::fs::write(e.rec("a", "go"), "")?;
    let (_, got) = e.finish(&run, &nodes).await?;
    assert!(got[0].contains("server.mjs"), "{}", got[0]);
    assert!(
        !got[1].contains("server.mjs"),
        "b launched the plugin: {}",
        got[1]
    );

    e.d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_plugin_whose_files_change_mid_run_is_refused_at_the_next_call_and_launch() -> TestResult
{
    let e = Env::boot().await?;
    let agent = e.agent("Worker").await?;
    let pkg = e.tmp.path().join("plugin");
    Env::write_echo_package(&pkg)?;
    e.install_source(json!({ "kind": "local_folder", "path": pkg }))
        .await?;
    let (status, body) = e.enable(ID, json!({ "kind": "app" })).await?;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let nodes = [("a", agent.as_str()), ("b", agent.as_str())];

    // The plugin's files edited while step a runs: the one "still allowed" check refuses it
    // as changed, the next helper call is refused and step b starts without its server.
    let ws = e.project("edited", false).await?;
    let still_allowed = async || {
        let (data, id) = (e.tmp.path().join("data"), PluginId::new(ID));
        let source = LibrarySourceId::new(format!("src_plugin_{ID}"));
        let layers = SavedPluginLayers::default();
        plugin_still_allowed(&data, &ws, &id, &source, &layers, PluginRunKind::Work)
            .await
            .map(|_| ())
    };
    assert_eq!(still_allowed().await, Ok(()));
    std::fs::write(e.rec("a", "hold"), "")?;
    let run = e.start(&ws, &nodes, true).await?;
    e.wait_started("a").await?;
    let mut server = std::fs::OpenOptions::new()
        .append(true)
        .open(pkg.join("server.mjs"))?;
    std::io::Write::write_all(&mut server, b"// changed\n")?;
    let refused = still_allowed().await;
    assert!(
        refused
            .as_ref()
            .is_err_and(|why| why.contains("files changed since approved")),
        "{refused:?}"
    );
    let echo = e.tool_call(&e.ticket(&run, "a", &ws), Some("echo")).await?;
    assert!(refused_call(&echo), "{echo}");
    std::fs::write(e.rec("a", "go"), "")?;
    let (_, got) = e.finish(&run, &nodes).await?;
    assert!(got[0].contains("server.mjs"), "{}", got[0]);
    assert!(
        !got[1].contains("server.mjs"),
        "b launched the edited plugin: {}",
        got[1]
    );
    e.d.shutdown().await;
    Ok(())
}

/// The `env` tool's answer anywhere in `v` (an object, or JSON text inside a string).
fn env_answer(v: &Value) -> Option<Value> {
    match v {
        Value::Object(o) if o.contains_key("prometheon") => Some(v.clone()),
        Value::Object(o) => o.values().find_map(env_answer),
        Value::Array(a) => a.iter().find_map(env_answer),
        Value::String(s) => serde_json::from_str::<Value>(s)
            .ok()
            .filter(|p| p.is_object() || p.is_array())
            .and_then(|p| env_answer(&p)),
        Value::Null | Value::Bool(_) | Value::Number(_) => None,
    }
}

#[tokio::test]
async fn the_plugin_environment_is_the_same_through_mcp_wiring_the_helper_an_action_and_a_context_provider()
-> TestResult {
    let e = Env::boot().await?;
    let agent = e.agent("Worker").await?;
    let pkg = e.tmp.path().join("plugin");
    Env::write_echo_package(&pkg)?;
    e.install_source(json!({ "kind": "local_folder", "path": pkg }))
        .await?;
    let (status, body) = e.enable(ID, json!({ "kind": "app" })).await?;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let ws = e.project("ws", false).await?;
    let nodes = [("a", agent.as_str())];
    std::fs::write(e.rec("a", "hold"), "")?;
    let run = e.start(&ws, &nodes, false).await?;
    e.wait_started("a").await?;

    // What the CLI was told to give the plugin's server: the names in its MCP config, with the
    // values the CLI itself has.
    let mcp: Value = serde_json::from_str(&std::fs::read_to_string(e.rec("a", "mcp"))?)?;
    let cli_env = std::fs::read_to_string(e.rec("a", "env"))?;
    let cli_env: std::collections::BTreeMap<&str, &str> =
        cli_env.lines().filter_map(|l| l.split_once('=')).collect();
    let names = mcp["mcpServers"][ID]["env"].as_object().ok_or("no env")?;
    let value_of = |n: &str| cli_env.get(n).map(|v| json!(v));
    let mut prometheon = serde_json::Map::new();
    for n in names.keys().filter(|n| n.starts_with("PROMETHEON_")) {
        prometheon.insert(n.clone(), value_of(n).unwrap_or(Value::Null));
    }
    let reads = names
        .contains_key("CARGO_MANIFEST_DIR")
        .then(|| value_of("CARGO_MANIFEST_DIR"))
        .flatten()
        .unwrap_or(Value::Null);
    let wired = json!({ "prometheon": prometheon, "reads": reads });

    // The helper, during the same step.
    let helper = e.tool_call(&e.ticket(&run, "a", &ws), Some("env")).await?;
    let helper = env_answer(&helper).ok_or_else(|| format!("helper: {helper}"))?;

    // A context provider for the same step.
    let paths = WorkspacePaths::of(&ws);
    let opt_in: std::collections::BTreeMap<
        flow_contracts::PluginId,
        flow_contracts::PluginOverride,
    > = serde_json::from_value(json!({ ID: { "context_providers": ["env"] } }))?;
    let (node_id, agent_id) = (NodeId::from("a"), AgentId::new(agent.as_str()));
    let context_node = flow_daemon::plugin_context::ContextNode {
        node_id: &node_id,
        agent_id: &agent_id,
        agent_file: None,
        flow_node: Some(&opt_in),
    };
    let ctx_run = flow_daemon::plugin_context::ContextRun {
        run_id: Some(&run),
        session: None,
        inflight: &e.d.state().tool_service.plugin_inflight,
    };
    let cancel = tokio_util::sync::CancellationToken::new();
    let data = e.tmp.path().join("data");
    let pinned = flow_daemon::plugin_context::pinned_plugin_context(
        flow_contracts::PluginRunKind::Work,
        &[context_node],
        &paths,
        Some(&data),
        "q",
        (ctx_run, &cancel),
    )
    .await;
    let part = (pinned.get(&node_id))
        .and_then(|p| p.parts.first())
        .map(|(_, t)| t.clone())
        .unwrap_or_default();
    let context = env_answer(&json!(part)).ok_or_else(|| format!("context: {part}"))?;

    // An action, outside any run.
    let (_, projects) = e.call(Method::GET, "/api/projects", None).await?;
    let project_id = (projects.as_array().into_iter().flatten())
        .find(|p| p["root_path"] == json!(ws))
        .and_then(|p| p["id"].as_str())
        .ok_or_else(|| format!("no project: {projects}"))?
        .to_owned();
    let action = format!("/api/plugins/{ID}/actions/env");
    let body = json!({ "project_id": project_id, "arguments": {} });
    let (status, acted) = e.call(Method::POST, &action, Some(body)).await?;
    assert_eq!(status, StatusCode::OK, "{acted}");
    let acted = env_answer(&acted).ok_or_else(|| format!("action: {acted}"))?;
    std::fs::write(e.rec("a", "go"), "")?;
    e.finish(&run, &nodes).await?;

    // The same names and values for one step through the MCP config, the helper and a context
    // provider; an action has no run, step, agent or session, and is of kind `action`.
    let readable = std::env::var("CARGO_MANIFEST_DIR")?;
    assert_eq!(wired["reads"], json!(readable), "{wired}");
    assert_eq!(helper, wired, "helper");
    assert_eq!(context, wired, "context provider");
    let want = |k: &str| wired["prometheon"][k].as_str().map(str::to_owned);
    assert_eq!(want("PROMETHEON_RUN_ID"), Some(run.to_string()));
    assert_eq!(want("PROMETHEON_NODE_ID"), Some("a".to_owned()));
    assert_eq!(want("PROMETHEON_AGENT_ID"), Some(agent.clone()));
    assert_eq!(want("PROMETHEON_INVOCATION_KIND"), Some("work".to_owned()));
    assert_eq!(want("PROMETHEON_HOST_API_VERSION"), Some("1".to_owned()));
    let mut expected = wired.clone();
    let one_step = [
        "PROMETHEON_RUN_ID",
        "PROMETHEON_NODE_ID",
        "PROMETHEON_AGENT_ID",
    ];
    if let Some(p) = expected["prometheon"].as_object_mut() {
        for k in one_step {
            p.remove(k);
        }
        p.insert("PROMETHEON_INVOCATION_KIND".to_owned(), json!("action"));
    }
    assert_eq!(acted, expected, "action");
    e.d.shutdown().await;
    Ok(())
}

impl Env {
    /// The fixture plugin committed in `work`, pushed to a bare `plugin.git`, and installed from
    /// its `file://` URL (off). Returns `work`, the bare repository and the copy path in `ws`.
    async fn git_plugin(&self) -> TestResult<(PathBuf, PathBuf)> {
        let (work, remote) = (
            self.tmp.path().join("work"),
            self.tmp.path().join("plugin.git"),
        );
        Env::write_package(&work)?;
        for args in [
            &["init", "-b", "main"][..],
            &["add", "."],
            &["commit", "-m", "v1"],
        ] {
            git(&work, args)?;
        }
        git(self.tmp.path(), &["clone", "--bare", "work", "plugin.git"])?;
        let url = format!("file://{}", remote.display());
        self.install_source(json!({ "kind": "git", "url": url }))
            .await?;
        Ok((work, remote))
    }
}

/// The copy of the fixture Git plugin in `ws`.
fn copy_in(ws: &Path) -> TestResult<PathBuf> {
    let dir = WorkspacePaths::of(ws).library_source_dir(&format!("src_plugin_{ID}").into());
    Ok(dir.ok_or("dir")?)
}

#[tokio::test]
async fn a_git_plugin_turned_on_for_the_app_is_fetched_into_and_effective_in_an_inheriting_project()
-> TestResult {
    let e = Env::boot().await?;
    let (ws, agent) = (
        e.project("inherits", false).await?,
        e.agent("Worker").await?,
    );
    e.git_plugin().await?;
    let (status, body) = e.enable(ID, json!({ "kind": "app" })).await?;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(copy_in(&ws)?.join(".git").is_dir());
    let (_, got) = e.run(&ws, &[("work", &agent)]).await?;
    assert!(got[0].contains("server.mjs"), "{}", got[0]);
    e.d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_symlinked_library_folder_is_refused_and_nothing_is_written_at_its_target() -> TestResult
{
    let e = Env::boot().await?;
    let ws = e.project("linked", false).await?;
    let outside = e.tmp.path().join("outside");
    std::fs::create_dir_all(&outside)?;
    let library = copy_in(&ws)?.parent().ok_or("parent")?.to_path_buf();
    std::os::unix::fs::symlink(&outside, &library)?;
    e.git_plugin().await?;

    let (status, body) = e
        .enable(ID, json!({ "kind": "project", "workspace": ws }))
        .await?;
    assert_eq!(
        (status, body.pointer("/plugin_refusal/code")),
        (
            StatusCode::CONFLICT,
            Some(&json!("symlinked_workspace_folder"))
        ),
        "{body}"
    );
    // An app-level turn-on names the project it could not make the copy in.
    let reset = json!({ "scope": { "kind": "project", "workspace": ws }, "enabled": null });
    let enablement = format!("/api/plugins/{ID}/enablement");
    e.call(Method::PUT, &enablement, Some(reset)).await?;
    let (status, body) = e.enable(ID, json!({ "kind": "app" })).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["copy_failures"][0]["workspace"], json!(ws), "{body}");
    assert_eq!(
        std::fs::read_dir(&outside)?.count(),
        0,
        "written through the link"
    );
    e.d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_git_file_at_the_copy_is_refused_and_the_repository_it_names_is_untouched() -> TestResult
{
    let e = Env::boot().await?;
    let ws = e.project("gitfile", false).await?;
    let other = e.tmp.path().join("other");
    std::fs::create_dir_all(&other)?;
    std::fs::write(other.join("keep.txt"), "mine\n")?;
    for args in [
        &["init", "-b", "main"][..],
        &["add", "."],
        &["commit", "-m", "mine"],
    ] {
        git(&other, args)?;
    }
    let head = git_out(&other, &["rev-parse", "HEAD"])?;
    let copy = copy_in(&ws)?;
    std::fs::create_dir_all(&copy)?;
    std::fs::write(
        copy.join(".git"),
        format!("gitdir: {}\n", other.join(".git").display()),
    )?;
    e.git_plugin().await?;

    let (status, body) = e
        .enable(ID, json!({ "kind": "project", "workspace": ws }))
        .await?;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(git_out(&other, &["rev-parse", "HEAD"])?, head);
    assert!(!other.join(".git/FETCH_HEAD").exists());
    assert!(!other.join("prometheon-plugin.json").exists() && copy.join(".git").is_file());
    e.d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_config_planted_in_an_old_copy_never_runs_when_the_plugin_is_updated() -> TestResult {
    use std::os::unix::fs::PermissionsExt as _;
    let e = Env::boot().await?;
    let ws = e.project("monitored", false).await?;
    let (work, remote) = e.git_plugin().await?;
    let (status, body) = e
        .enable(ID, json!({ "kind": "project", "workspace": ws }))
        .await?;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let copy = copy_in(&ws)?;
    let (marker, hook) = (e.tmp.path().join("ran"), e.tmp.path().join("monitor.sh"));
    std::fs::write(&hook, format!("#!/bin/sh\ntouch '{}'\n", marker.display()))?;
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755))?;
    git(
        &copy,
        &["config", "core.fsmonitor", &hook.to_string_lossy()],
    )?;

    publish(&work, &remote, "2.0.0")?;
    let update = format!("/api/plugins/{ID}/update");
    let (_, diff) = e
        .call(Method::POST, &update, Some(json!({ "apply": false })))
        .await?;
    let approve = json!({ "apply": true, "approved_review_hash": diff["review_hash"], "expected_pin": diff["to_pin"],
        "confirmed_notice_hash": diff["notice"]["notice_hash"] });
    let (status, applied) = e.call(Method::POST, &update, Some(approve)).await?;
    assert_eq!(status, StatusCode::OK, "{applied}");
    assert!(applied.get("copy_failures").is_none(), "{applied}");
    assert!(!marker.exists(), "the planted fsmonitor ran");
    let config = std::fs::read_to_string(copy.join(".git/config"))?;
    assert!(!config.contains("fsmonitor"), "{config}");
    let m: Value = serde_json::from_str(&std::fs::read_to_string(
        copy.join("prometheon-plugin.json"),
    )?)?;
    assert_eq!(m["version"], json!("2.0.0"));
    e.d.shutdown().await;
    Ok(())
}
