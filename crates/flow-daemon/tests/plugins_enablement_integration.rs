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
    time::{Duration, Instant, SystemTime},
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
        let req = json!({ "source": source, "approved_review_hash": shown["review_hash"], "expected_pin": shown["pin"] });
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
    // The agent file's permission setting is kept at its safe value.
    let safe = r#"PROMETHEON_PLUGIN_SETTINGS_JSON={"limit":7,"write":false}"#;
    assert!(got[2].lines().any(|l| l == safe), "{}", got[2]);

    // Off for the app and this project: neither a user agent nor the imported file turns it on.
    let (_, other) = e
        .run(&off_ws, &[("kept", &kept), ("imported", imported)])
        .await?;
    assert!(other.iter().all(|r| !r.contains("server.mjs")), "{other:?}");

    // A settings file that cannot be read: no plugin for the run, even one the app has on (read
    // as an empty project layer, the app layer alone would turn it on).
    assert_eq!(
        e.enable(ID, json!({ "kind": "app" })).await?.0,
        StatusCode::NO_CONTENT
    );
    let saved = std::fs::read_to_string(&settings)?;
    std::fs::write(&settings, "{ not json")?;
    let (_, unread) = e.run(&on_ws, &[("dropped", &dropped)]).await?;
    assert!(!unread[0].contains("server.mjs"), "{}", unread[0]);
    std::fs::write(&settings, saved)?;
    let off = json!({ "scope": { "kind": "app" }, "enabled": false });
    let enablement = format!("/api/plugins/{ID}/enablement");
    assert_eq!(
        e.call(Method::PUT, &enablement, Some(off)).await?.0,
        StatusCode::NO_CONTENT
    );

    // What the plugin may do changed after approval: it needs approval and is never injected.
    let manifest = plugin.join("prometheon-plugin.json");
    let mut m: Value = serde_json::from_str(&std::fs::read_to_string(&manifest)?)?;
    m["env_names"] = json!(["HOME"]);
    std::fs::write(&manifest, m.to_string())?;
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
    // No workspace has fetched it yet: it can be turned on for the app.
    assert_eq!(
        e.enable(ID, json!({ "kind": "app" })).await?.0,
        StatusCode::NO_CONTENT
    );

    let copy =
        |ws: &Path| WorkspacePaths::of(ws).library_source_dir(&format!("src_plugin_{ID}").into());
    let (git_copy, plain) = (copy(&cloned).ok_or("dir")?, copy(&bare).ok_or("dir")?);
    std::fs::create_dir_all(git_copy.parent().ok_or("parent")?)?;
    git(e.tmp.path(), &["clone", &url, &git_copy.to_string_lossy()])?;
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
