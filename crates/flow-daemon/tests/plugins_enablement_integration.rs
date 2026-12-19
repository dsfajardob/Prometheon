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

use std::{
    collections::BTreeSet,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentId, EdgeKind, FlowEdge, FlowGraph, FlowId, FlowNode, NodeId, NodeKind, NodePosition,
    OutputKind, PortId, RunId, WorkspacePaths, default_ports_for_kind, ports,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, run_manager::RunLaunch, start_daemon_with_detector,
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
    /// config it was given, its stdin and its environment, then running the fake CLI.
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
                 if [ \"$prev\" = --mcp-config ]; then cat \"$a\" >> \"$r\"; fi; prev=\"$a\"; done\n\
                 env | sort >> \"$r\"; cat > \"$r.in\"; cat \"$r.in\" >> \"$r\"\n\
                 exec node '{fake}' --provider claude \"$@\" < \"$r.in\"\n"
            ),
        )?;
        std::fs::set_permissions(bin.join("claude"), std::fs::Permissions::from_mode(0o755))?;
        let det = HostCliProviderDetector::with_options(Some(vec![bin]), Duration::from_secs(2));
        let config = DaemonConfig {
            data_dir: tmp.path().join("data"),
            port: 0,
            ..DaemonConfig::default()
        };
        let d = start_daemon_with_detector(config, Arc::new(det)).await?;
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

    /// Installs the fixture plugin (one MCP server, one integer setting) from `dir`, off.
    async fn install(&self, dir: &Path) -> TestResult {
        let src = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/plugins")
            .join(ID);
        std::fs::create_dir_all(dir)?;
        let mut m: Value = serde_json::from_str(&std::fs::read_to_string(
            src.join("prometheon-plugin.json"),
        )?)?;
        m["settings_schema"] = json!([{ "key": "limit", "label": "Limit", "field_type": "integer",
            "default_value": 5, "min": 1, "max": 9 }]);
        std::fs::write(dir.join("prometheon-plugin.json"), m.to_string())?;
        std::fs::copy(src.join("server.mjs"), dir.join("server.mjs"))?;
        let source = json!({ "kind": "local_folder", "path": dir });
        let (_, shown) = self
            .call(Method::POST, "/api/plugins/preview", Some(source.clone()))
            .await?;
        let req = json!({ "source": source, "approved_review_hash": shown["review_hash"], "expected_pin": shown["pin"] });
        let (status, body) = self
            .call(Method::POST, "/api/plugins/install", Some(req))
            .await?;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        Ok(())
    }

    /// A project folder (a Git repository when `git`) and its canonical path.
    async fn project(&self, name: &str, git: bool) -> TestResult<PathBuf> {
        let ws = self.tmp.path().join(name);
        std::fs::create_dir_all(&ws)?;
        let ws = std::fs::canonicalize(ws)?;
        if git {
            std::fs::write(ws.join("README.md"), "x\n")?;
            for args in [
                &["init", "-b", "main"][..],
                &["add", "."],
                &["commit", "-m", "init"],
            ] {
                let id = [
                    "-c",
                    "user.name=T",
                    "-c",
                    "user.email=t@t.local",
                    "-c",
                    "commit.gpgsign=false",
                ];
                assert!(
                    Command::new("git")
                        .arg("-C")
                        .arg(&ws)
                        .args(id)
                        .args(args)
                        .output()?
                        .status
                        .success()
                );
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
        for (id, agent) in nodes {
            let kind = NodeKind::Agent {
                agent_id: Some(AgentId::new(*agent)),
                overrides: None,
                output_globs: Vec::new(),
                required_output: Some(OutputKind::Text),
            };
            graph.push(node(id, kind));
            edges.push(FlowEdge {
                id: format!("e_{id}"),
                source_node: NodeId::from("start"),
                source_port: PortId::from(ports::START_OUT),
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
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let (_, body) = self
                .call(Method::GET, &format!("/api/runs/{}", started.run_id), None)
                .await?;
            let status = body
                .pointer("/summary/status")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            if matches!(status.as_str(), "Queued" | "Running") && Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
            assert_eq!(status, "Succeeded", "{body}");
            break;
        }
        let mut got = Vec::new();
        for (node, _) in nodes {
            let rec = self.tmp.path().join(format!("rec.{node}"));
            got.push(std::fs::read_to_string(&rec)?.replace(started.run_id.as_str(), "RUN"));
            std::fs::remove_file(rec)?;
        }
        Ok((started.run_id, got))
    }
}

fn files_under(dir: &Path) -> BTreeSet<PathBuf> {
    let mut out = BTreeSet::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        out.insert(e.path());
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

    // On for one project, and off there for one agent only.
    let enable = json!({ "scope": project, "enabled": true });
    let (status, _) = e
        .call(
            Method::PUT,
            &format!("/api/plugins/{ID}/enablement"),
            Some(enable),
        )
        .await?;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let settings = WorkspacePaths::of(&on_ws).settings_file;
    let mut ps: Value = serde_json::from_str(&std::fs::read_to_string(&settings)?)?;
    ps["agent_overrides"] =
        json!([{ "agent_id": dropped, "changes": { "plugins": { ID: { "enabled": false } } } }]);
    std::fs::write(&settings, ps.to_string())?;

    let (run_id, got) = e
        .run(&on_ws, &[("kept", &kept), ("dropped", &dropped)])
        .await?;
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
        r#"PROMETHEON_PLUGIN_SETTINGS_JSON={"limit":7}"#.to_owned(),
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

    let (_, other) = e.run(&off_ws, &[("kept", &kept)]).await?;
    assert!(
        !other[0].contains("server.mjs"),
        "on in another project: {}",
        other[0]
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
