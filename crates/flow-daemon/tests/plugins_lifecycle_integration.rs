#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! The installed-plugin registry: list, preview and install write only the registry file, pin
//! the reviewed files, refuse what changed since, and keep installed plugins out of the legacy
//! library injection. Fake CLIs only.

mod support;

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentId, CliProviderDetector, EdgeKind, FlowEdge, FlowGraph, FlowId, FlowNode,
    HarnessDetection, NodeId, NodeKind, NodePosition, OutputKind, PluginState, PluginsListResponse,
    PortId, RunDetailsResponse, RunStatus, default_ports_for_kind, ports,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, run_manager::RunLaunch, start_daemon_with_detector,
};
use flow_harnesses::HostCliProviderDetector;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// No CLI is probed.
struct NoClis;
#[async_trait]
impl CliProviderDetector for NoClis {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![]
    }
}

async fn boot(data: &Path, detector: Arc<dyn CliProviderDetector>) -> TestResult<RunningDaemon> {
    let config = DaemonConfig {
        data_dir: data.to_path_buf(),
        port: 0,
        plugin_clone_dir: data.join("clones"),
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    Ok(start_daemon_with_detector(support::accepted(config), detector).await?)
}

async fn call(
    d: &RunningDaemon,
    m: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, Value)> {
    let req = Request::builder()
        .method(m)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json");
    let body = body.map_or_else(Body::empty, |b| Body::from(b.to_string()));
    let resp = d.router().oneshot(req.body(body)?).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

async fn preview(d: &RunningDaemon, source: &Value) -> TestResult<(StatusCode, Value)> {
    call(
        d,
        Method::POST,
        "/api/plugins/preview",
        Some(source.clone()),
    )
    .await
}

/// Installs with the hash and pin from `preview`.
async fn install(
    d: &RunningDaemon,
    source: &Value,
    preview: &Value,
) -> TestResult<(StatusCode, Value)> {
    let req = json!({ "source": source, "approved_review_hash": preview["review_hash"],
                      "expected_pin": preview["pin"],
                      "confirmed_notice_hash": preview["notice"]["notice_hash"] });
    call(d, Method::POST, "/api/plugins/install", Some(req)).await
}

async fn list(d: &RunningDaemon) -> TestResult<PluginsListResponse> {
    let (status, body) = call(d, Method::GET, "/api/plugins", None).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    Ok(serde_json::from_value(body)?)
}

fn files_under(dir: &Path) -> BTreeSet<PathBuf> {
    let mut out = BTreeSet::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if e.path().is_dir() {
            out.extend(files_under(&e.path()));
        } else {
            out.insert(e.path());
        }
    }
    out
}

/// Copies the fixture plugin into `dest` with `plugin_id` and `edit` applied to its manifest.
fn fixture_copy(dest: &Path, plugin_id: &str, edit: impl Fn(&mut Value)) -> TestResult<Value> {
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/plugins/fixture-notes");
    std::fs::create_dir_all(dest)?;
    let mut manifest: Value = serde_json::from_str(&std::fs::read_to_string(
        src.join("prometheon-plugin.json"),
    )?)?;
    manifest["plugin_id"] = json!(plugin_id);
    edit(&mut manifest);
    std::fs::write(dest.join("prometheon-plugin.json"), manifest.to_string())?;
    std::fs::copy(src.join("server.mjs"), dest.join("server.mjs"))?;
    Ok(json!({ "kind": "local_folder", "path": dest }))
}

fn git(dir: &Path, args: &[&str]) -> TestResult<String> {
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
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned().into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn refusal(body: &Value) -> &str {
    body.pointer("/plugin_refusal/code")
        .and_then(Value::as_str)
        .unwrap_or("")
}

fn state_of(list: &PluginsListResponse, id: &str) -> Option<(PluginState, Option<String>)> {
    let e = list.installed.iter().find(|e| e.manifest.plugin_id == id)?;
    Some((e.state, e.state_reason.clone()))
}

#[tokio::test]
async fn plugins_list_preview_and_install_write_only_the_registry() -> TestResult {
    let (data, tmp) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path(), Arc::new(NoClis)).await?;
    let before = files_under(data.path());

    // AC1/AC2: bundled plugins are available, not installed; a GET writes nothing.
    let listed = list(&d).await?;
    assert!(listed.installed.is_empty() && !listed.available.is_empty());
    assert!(listed.available.iter().all(|e| e.record.is_none()));
    assert_eq!(files_under(data.path()), before, "a GET writes nothing");

    // AC3/AC4 on a local folder: the install must match the previewed hash and pin.
    let notes = tmp.path().join("notes");
    let source = fixture_copy(&notes, "fixture-notes", |_| {})?;
    let (status, shown) = preview(&d, &source).await?;
    assert_eq!(status, StatusCode::OK, "{shown}");
    assert_eq!(
        shown["trust_review"]["reads_env"],
        json!(["PATH", "PROMETHEON_FIXTURE_UNSET_VAR"])
    );
    assert_eq!(shown["pin"]["kind"], "content_hash");
    let mut stale = shown.clone();
    stale["review_hash"] = json!("stale");
    let (status, body) = install(&d, &source, &stale).await?;
    assert_eq!(
        (status, refusal(&body)),
        (StatusCode::CONFLICT, "review_changed")
    );
    std::fs::write(notes.join("server.mjs"), "// changed after the preview\n")?;
    let (status, body) = install(&d, &source, &shown).await?;
    assert_eq!(
        (status, refusal(&body)),
        (StatusCode::CONFLICT, "review_changed"),
        "code changed"
    );
    let (_, shown) = preview(&d, &source).await?;
    let (status, body) = install(&d, &source, &shown).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        (body["state"].as_str(), &body["record"]["pin"]),
        (Some("off"), &shown["pin"])
    );
    let (status, body) = install(&d, &source, &shown).await?;
    assert_eq!(
        (status, refusal(&body)),
        (StatusCode::UNPROCESSABLE_ENTITY, "duplicate_plugin")
    );

    // Ruling 1 and fix 5: unknown capability or schema 3 previews as incompatible, refused at install.
    let odd = fixture_copy(&tmp.path().join("odd"), "fixture-odd", |m| {
        m["capabilities"] = json!(["hooks"])
    })?;
    let v3 = fixture_copy(&tmp.path().join("v3"), "fixture-v3", |m| {
        m["schema_version"] = json!(3)
    })?;
    for source in [odd, v3] {
        let (status, shown) = preview(&d, &source).await?;
        assert_eq!(
            (status, &shown["compatibility"]["status"]),
            (StatusCode::OK, &json!("incompatible"))
        );
        let (status, body) = install(&d, &source, &shown).await?;
        assert_eq!(
            (status, refusal(&body)),
            (StatusCode::UNPROCESSABLE_ENTITY, "incompatible")
        );
    }

    // AC3/AC4 on a Git URL: a local bare repository, pinned at its commit, no clone left behind.
    let work = tmp.path().join("work");
    fixture_copy(&work, "fixture-git", |_| {})?;
    git(&work, &["init", "-b", "main"])?;
    git(&work, &["add", "."])?;
    git(&work, &["commit", "-m", "v1"])?;
    let commit = git(&work, &["rev-parse", "HEAD"])?;
    git(tmp.path(), &["clone", "--bare", "work", "plugin.git"])?;
    let clones = || -> usize {
        let names = std::fs::read_dir(data.path().join("clones"))
            .into_iter()
            .flatten()
            .flatten();
        names
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("prometheon-plugin-")
            })
            .count()
    };
    let clones_before = clones();
    let url = format!("file://{}", tmp.path().join("plugin.git").display());
    let git_source = json!({ "kind": "git", "url": url });
    let (status, shown) = preview(&d, &git_source).await?;
    assert_eq!(
        (status, &shown["pin"]["commit"]),
        (StatusCode::OK, &json!(commit)),
        "{shown}"
    );
    let (status, body) = install(&d, &git_source, &shown).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(clones(), clones_before, "the temporary clone is removed");

    // Fixes 1 and 3: changed code, a deleted folder or a manifest gone to schema 3 is never approved.
    let gone = tmp.path().join("gone");
    let v3_later = tmp.path().join("v3-later");
    for (dir, id) in [(&gone, "fixture-gone"), (&v3_later, "fixture-v3-later")] {
        let source = fixture_copy(dir, id, |_| {})?;
        let (_, shown) = preview(&d, &source).await?;
        assert_eq!(install(&d, &source, &shown).await?.0, StatusCode::CREATED);
    }
    let listed = list(&d).await?;
    let env = listed.installed[0]
        .env
        .iter()
        .map(|v| (v.name.as_str(), v.is_set))
        .collect::<Vec<_>>();
    assert_eq!(
        env,
        [("PATH", true), ("PROMETHEON_FIXTURE_UNSET_VAR", false)]
    );
    assert_eq!(
        state_of(&listed, "fixture-notes"),
        Some((PluginState::Off, None))
    );
    assert_eq!(
        state_of(&listed, "fixture-git"),
        Some((PluginState::Off, None))
    );
    std::fs::write(notes.join("server.mjs"), "// changed after the install\n")?;
    std::fs::remove_dir_all(&gone)?;
    fixture_copy(&v3_later, "fixture-v3-later", |m| {
        m["schema_version"] = json!(3)
    })?;
    let listed = list(&d).await?;
    let changed = Some((
        PluginState::NeedsApproval,
        Some("files changed since approved".to_owned()),
    ));
    assert_eq!(state_of(&listed, "fixture-notes"), changed);
    assert!(matches!(
        state_of(&listed, "fixture-gone"),
        Some((PluginState::Incompatible, Some(_)))
    ));
    let v3_entry = listed
        .installed
        .iter()
        .find(|e| e.manifest.plugin_id == "fixture-v3-later");
    let v3_entry = v3_entry.ok_or("schema 3 plugin dropped from the list")?;
    assert_eq!(v3_entry.state, PluginState::Incompatible);
    let reason = serde_json::to_value(&v3_entry.compatibility)?;
    assert_eq!(reason["reason"]["reason"], "unsupported_schema_version");

    // AC5: the data dir gained only the registry (the clone folder is left empty).
    let added: Vec<_> = files_under(data.path())
        .difference(&before)
        .cloned()
        .collect();
    assert_eq!(added, [data.path().join("library-sources.json")]);

    // A workspace's Git copy at the approved commit is approved; an uncommitted edit is not. (Here
    // rather than in its own test: a concurrent Git install would upset the clone count above.)
    let installed_git = listed
        .installed
        .iter()
        .find(|e| e.manifest.plugin_id == "fixture-git")
        .and_then(|e| e.record.as_ref());
    assert!(installed_git.is_some_and(|r| r.content_hash.is_some()));
    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(&ws)?;
    let project = json!({ "name": "Git copy", "description": "", "root_path": ws });
    let (status, project) = call(&d, Method::POST, "/api/projects", Some(project)).await?;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let copy = ws.join(".prometheon/library/src_plugin_fixture-git");
    std::fs::create_dir_all(copy.parent().ok_or("no parent")?)?;
    git(tmp.path(), &["clone", &url, &copy.to_string_lossy()])?;
    assert_eq!(
        state_of(&list(&d).await?, "fixture-git"),
        Some((PluginState::Off, None))
    );
    std::fs::write(copy.join("server.mjs"), "// edited, not committed\n")?;
    assert_eq!(state_of(&list(&d).await?, "fixture-git"), changed);
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_secret_anywhere_in_the_package_is_refused() -> TestResult {
    let (data, tmp) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path(), Arc::new(NoClis)).await?;
    let key = format!("{}{}", "sk-proj-", "a1".repeat(12));
    let big = format!("{}\nconst k = '{key}';\n", "// filler\n".repeat(30_000));
    for (id, rel, body) in [
        ("big", "assets/big.js", big),
        ("deps", "node_modules/dep/index.js", key.clone()),
    ] {
        let dir = tmp.path().join(id);
        let source = fixture_copy(&dir, id, |_| {})?;
        let file = dir.join(rel);
        std::fs::create_dir_all(file.parent().ok_or("no parent")?)?;
        std::fs::write(&file, &body)?;
        let (status, body) = preview(&d, &source).await?;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(
            body["fields"][0]["field"],
            json!(format!("files.{rel}")),
            "{body}"
        );
    }
    d.shutdown().await;
    Ok(())
}

/// A `claude` shim that records its arguments, the MCP config it was given and its stdin, then
/// runs the fake CLI.
fn recording_claude(bin: &Path, rec: &Path) -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let fake = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/fake-cli-provider.mjs");
    let (fake, rec) = (std::fs::canonicalize(fake)?, rec.display());
    let script = format!(
        "#!/usr/bin/env sh\nif [ -z \"$FLOW_NODE_ID\" ]; then exec node '{}' --provider claude \"$@\"; fi\n\
         prev=''; for a in \"$@\"; do echo \"ARG $a\" >> '{rec}'; \
         if [ \"$prev\" = --mcp-config ]; then cat \"$a\" >> '{rec}'; fi; prev=\"$a\"; done\n\
         cat > '{rec}.stdin'; cat '{rec}.stdin' >> '{rec}'\n\
         exec node '{}' --provider claude \"$@\" < '{rec}.stdin'\n",
        fake.display(),
        fake.display()
    );
    std::fs::write(bin.join("claude"), script)?;
    std::fs::set_permissions(bin.join("claude"), std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

fn node(id: &str, kind: NodeKind) -> FlowNode {
    let (inputs, outputs) = default_ports_for_kind(&kind);
    let (id, label) = (NodeId::from(id), id.to_owned());
    FlowNode {
        id,
        label,
        position: NodePosition::default(),
        kind,
        inputs,
        outputs,
        ui_meta: None,
    }
}

fn one_agent_flow(agent_id: AgentId) -> FlowGraph {
    let agent = NodeKind::Agent {
        agent_id: Some(agent_id),
        overrides: None,
        output_globs: Vec::new(),
        required_output: Some(OutputKind::Text),
    };
    let edge = FlowEdge {
        id: "e_work".to_owned(),
        source_node: NodeId::from("start"),
        source_port: PortId::from(ports::START_OUT),
        target_node: NodeId::from("work"),
        target_port: PortId::from(ports::HARNESS_IN_PROMPT),
        kind: EdgeKind::Forward,
        interaction: None,
        when: None,
        is_default: None,
        fan_out: None,
        handoff_mode: None,
    };
    let nodes = vec![
        node("start", NodeKind::Start {}),
        node("work", agent),
        node("end", NodeKind::End {}),
    ];
    let (id, name, description) = (
        FlowId::from("flw_plugin_legacy"),
        "Legacy".to_owned(),
        String::new(),
    );
    FlowGraph {
        id,
        name,
        description,
        nodes,
        edges: vec![edge],
        ui_meta: None,
    }
}

#[tokio::test]
async fn an_installed_plugin_named_in_enabled_plugins_is_not_injected_by_the_legacy_path()
-> TestResult {
    let tmp = TempDir::new()?;
    let (bin, ws, rec) = (
        tmp.path().join("bin"),
        tmp.path().join("ws"),
        tmp.path().join("work.rec"),
    );
    for dir in [&bin, &ws] {
        std::fs::create_dir_all(dir)?;
    }
    recording_claude(&bin, &rec)?;
    let detector = HostCliProviderDetector::with_options(
        Some(vec![bin.clone()]),
        Duration::from_millis(1_500),
    );
    let d = boot(&tmp.path().join("data"), Arc::new(detector)).await?;

    // An installed plugin with a skill and an MCP server, unapproved since its skill changed.
    let plugin = tmp.path().join("plugin");
    let source = fixture_copy(&plugin, "fixture-notes", |m| {
        m["capabilities"] = json!(["mcp_tools", "skill"]);
        m["skill_file"] = json!("SKILL.md");
    })?;
    std::fs::write(plugin.join("SKILL.md"), "PLUGIN-SKILL-MARKER v1\n")?;
    let (_, shown) = preview(&d, &source).await?;
    assert_eq!(install(&d, &source, &shown).await?.0, StatusCode::CREATED);
    std::fs::write(plugin.join("SKILL.md"), "PLUGIN-SKILL-MARKER v2\n")?;
    let listed = list(&d).await?;
    assert_eq!(
        listed.installed.first().map(|e| e.state),
        Some(PluginState::NeedsApproval)
    );

    // The project tries to turn it on through the legacy settings route.
    let project = json!({ "name": "Legacy", "description": "", "root_path": ws });
    let (status, project) = call(&d, Method::POST, "/api/projects", Some(project)).await?;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    // The project already holds settings for it: a refused request must leave them as they are.
    let settings_file = flow_contracts::WorkspacePaths::of(ws.as_path()).settings_file;
    std::fs::create_dir_all(settings_file.parent().ok_or("no parent")?)?;
    let kept = r#"{"plugin_settings":{"fixture-notes":{"limit":3}}}"#;
    std::fs::write(&settings_file, kept)?;
    let enable = json!({ "enabled": true, "settings": {}, "project_id": project["id"] });
    let uri = "/api/library/plugins/fixture-notes/settings";
    let (status, body) = call(&d, Method::PUT, uri, Some(enable)).await?;
    // Turning on a plugin that needs approval is refused (PLUGON-02), and nothing is written.
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(refusal(&body), "not_approved");
    assert_eq!(std::fs::read_to_string(&settings_file)?, kept);

    let agent = json!({ "project_id": null, "name": "Worker", "role": "Worker", "avatar_cas_hash": null,
        "runtime": { "runtime_kind": "cli_harness", "provider": "ClaudeCode", "model": "claude-sonnet-4-6",
            "effort": null, "system_prompt": "You build things.", "main_prompt": "Do the task.",
            "tools": { "read": true, "edit": true, "shell": false, "web": false, "library_item_ids": [] } },
        "output_contract": { "kind": "any" },
        "budgets": { "timeout_secs": 30, "max_turns": null, "max_consults": null } });
    let (status, agent) = call(&d, Method::POST, "/api/agents", Some(agent)).await?;
    assert_eq!(status, StatusCode::CREATED, "{agent}");
    let agent_id: AgentId = serde_json::from_value(agent["id"].clone())?;
    let launch = RunLaunch::Graph {
        flow: one_agent_flow(agent_id),
        workspace_root: Some(ws),
        session: None,
    };
    let started = d
        .state()
        .run_manager
        .start_run(launch)
        .await
        .map_err(|e| format!("start_run: {e:?}"))?;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let (_, details) = call(
            &d,
            Method::GET,
            &format!("/api/runs/{}", started.run_id),
            None,
        )
        .await?;
        let details: RunDetailsResponse = serde_json::from_value(details)?;
        if matches!(
            details.summary.status,
            RunStatus::Queued | RunStatus::Running
        ) && Instant::now() < deadline
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        }
        assert_eq!(details.summary.status, RunStatus::Succeeded, "{details:?}");
        break;
    }
    let recorded = std::fs::read_to_string(&rec)?;
    assert!(recorded.contains("ARG "), "the CLI ran: {recorded}");
    assert!(
        !recorded.contains("PLUGIN-SKILL-MARKER"),
        "skill injected: {recorded}"
    );
    assert!(
        !recorded.contains("server.mjs"),
        "MCP server injected: {recorded}"
    );
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn an_unreadable_package_is_refused_and_never_listed_compatible() -> TestResult {
    let (data, tmp) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path(), Arc::new(NoClis)).await?;
    let unreadable = |body: &Value| {
        body.pointer("/plugin_refusal/reason/reason")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned()
    };

    // A nested `.git` folder is refused at preview.
    let nested = tmp.path().join("nested");
    let source = fixture_copy(&nested, "fixture-nested", |_| {})?;
    std::fs::create_dir_all(nested.join("lib/.git"))?;
    std::fs::write(nested.join("lib/.git/x.mjs"), "export {};\n")?;
    let (status, body) = preview(&d, &source).await?;
    assert_eq!(
        (status, refusal(&body), unreadable(&body).as_str()),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            "incompatible",
            "package_unreadable"
        ),
        "{body}"
    );

    // An MCP server started from the package's own (unpinned) .git folder is refused.
    for (n, arg) in [
        ".git/hooks/run.mjs",
        ".GIT/hooks/x.mjs",
        ".git./x",
        "GIT~1/hooks/x.mjs",
    ]
    .iter()
    .enumerate()
    {
        let dir = tmp.path().join(format!("into-git-{n}"));
        let into_git = fixture_copy(&dir, "fixture-into-git", |m| {
            m["mcp_server"]["args"] = json!([arg]);
        })?;
        let (status, body) = preview(&d, &into_git).await?;
        assert_eq!(
            (status, unreadable(&body).as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, "package_unreadable"),
            "{arg}: {body}"
        );
    }

    // A FIFO is refused promptly instead of blocking the read.
    let fifo = tmp.path().join("fifo");
    let source = fixture_copy(&fifo, "fixture-fifo", |_| {})?;
    let made = Command::new("mkfifo").arg(fifo.join("pipe.mjs")).status()?;
    assert!(made.success());
    let (status, body) =
        tokio::time::timeout(Duration::from_secs(10), preview(&d, &source)).await??;
    assert_eq!(
        (status, unreadable(&body).as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, "package_unreadable"),
        "{body}"
    );

    // An installed package that became unreadable is listed incompatible, never compatible.
    let later = tmp.path().join("later");
    let source = fixture_copy(&later, "fixture-later", |_| {})?;
    let (_, shown) = preview(&d, &source).await?;
    assert_eq!(install(&d, &source, &shown).await?.0, StatusCode::CREATED);
    std::fs::create_dir_all(later.join("lib/.git"))?;
    let listed = list(&d).await?;
    let e = listed
        .installed
        .iter()
        .find(|e| e.manifest.plugin_id == "fixture-later")
        .ok_or("unreadable plugin dropped from the list")?;
    assert_eq!(e.state, PluginState::Incompatible);
    let compatibility = serde_json::to_value(&e.compatibility)?;
    assert_eq!(
        (&compatibility["status"], &compatibility["reason"]["reason"]),
        (&json!("incompatible"), &json!("package_unreadable")),
        "{compatibility}"
    );
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn the_legacy_source_routes_refuse_an_installed_plugins_source() -> TestResult {
    let (data, tmp) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path(), Arc::new(NoClis)).await?;
    let source = fixture_copy(&tmp.path().join("p"), "fixture-owned", |_| {})?;
    let (_, shown) = preview(&d, &source).await?;
    assert_eq!(install(&d, &source, &shown).await?.0, StatusCode::CREATED);
    let registry = data.path().join("library-sources.json");
    let before = std::fs::read_to_string(&registry)?;

    let uri = "/api/library/sources/src_plugin_fixture-owned";
    let reinstall = json!({ "location": tmp.path().join("p"), "selected_item_ids": [] });
    for (m, path, body) in [
        (
            Method::POST,
            format!("{uri}/update"),
            Some(json!({ "apply": true })),
        ),
        (Method::DELETE, uri.to_owned(), None),
    ] {
        let (status, body) = call(&d, m, &path, body).await?;
        assert_eq!(status, StatusCode::CONFLICT, "{path}: {body}");
        assert_eq!(
            body["detail"],
            "this source belongs to an installed plugin; manage it from Plugins"
        );
    }
    // The src_plugin_ prefix is reserved for installed plugins, in any case.
    for id in ["src_plugin_fixture-owned", "SRC_PLUGIN_fixture-owned"] {
        let path = format!("/api/library/sources/{id}/install");
        let (status, body) = call(&d, Method::POST, &path, Some(reinstall.clone())).await?;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(body["fields"][0]["code"], "reserved_id");
    }
    assert_eq!(std::fs::read_to_string(&registry)?, before);
    d.shutdown().await;
    Ok(())
}

async fn update(d: &RunningDaemon, body: Value) -> TestResult<(StatusCode, Value)> {
    call(
        d,
        Method::POST,
        "/api/plugins/fixture-life/update",
        Some(body),
    )
    .await
}

#[tokio::test]
async fn update_roll_back_and_uninstall_with_data_cleanup() -> TestResult {
    let (data, tmp) = (TempDir::new()?, TempDir::new()?);
    // A fake claude (never run) so a project agent can be created for the in-use check.
    let bin = tmp.path().join("bin");
    std::fs::create_dir_all(&bin)?;
    recording_claude(&bin, &tmp.path().join("unused.rec"))?;
    let detector = HostCliProviderDetector::with_options(
        Some(vec![bin.clone()]),
        Duration::from_millis(1_500),
    );
    let d = boot(data.path(), Arc::new(detector)).await?;
    let dir = tmp.path().join("life");
    let source = fixture_copy(&dir, "fixture-life", |_| {})?;
    let (_, shown) = preview(&d, &source).await?;
    assert_eq!(install(&d, &source, &shown).await?.0, StatusCode::CREATED);
    let registry = data.path().join("library-sources.json");
    let v1 = std::fs::read_to_string(&registry)?;

    // AC1: a widened version is previewed with its diff, and nothing changes.
    fixture_copy(&dir, "fixture-life", |m| {
        m["version"] = json!("2.0.0");
        m["env_names"] = json!(["HOME"]);
    })?;
    let (status, diff) = update(&d, json!({ "apply": false })).await?;
    assert_eq!(status, StatusCode::OK, "{diff}");
    assert_eq!(
        (&diff["from_version"], &diff["to_version"]),
        (&json!("1.0.0"), &json!("2.0.0"))
    );
    assert_eq!(
        (&diff["from_pin"], &diff["diff"]["widens"]),
        (&shown["pin"], &json!(true))
    );
    assert_eq!(diff["diff"]["added"]["reads_env"], json!(["HOME"]));
    assert_eq!(std::fs::read_to_string(&registry)?, v1);
    // AC3: it needs approval meanwhile.
    let needs = state_of(&list(&d).await?, "fixture-life").map(|s| s.0);
    assert_eq!(needs, Some(PluginState::NeedsApproval));

    // AC2: applying it needs the new review's hash; an incompatible version is refused.
    for (body, code) in [
        (json!({ "apply": true }), "not_approved"),
        (
            json!({ "apply": true, "approved_review_hash": "stale" }),
            "review_changed",
        ),
    ] {
        let (status, body) = update(&d, body).await?;
        assert_eq!(
            (status, refusal(&body)),
            (StatusCode::CONFLICT, code),
            "{body}"
        );
    }
    let approve = json!({ "apply": true, "approved_review_hash": diff["review_hash"] });
    let (status, body) = update(&d, approve.clone()).await?;
    assert_eq!(
        (status, refusal(&body)),
        (StatusCode::CONFLICT, "review_changed"),
        "no pin"
    );
    let mut approve = approve;
    approve["expected_pin"] = diff["to_pin"].clone();
    let (status, body) = update(&d, approve.clone()).await?;
    assert_eq!(
        (status, refusal(&body)),
        (StatusCode::CONFLICT, "notice_not_confirmed"),
        "a new version shows its notice again"
    );
    approve["confirmed_notice_hash"] = diff["notice"]["notice_hash"].clone();
    let (status, applied) = update(&d, approve).await?;
    assert_eq!(status, StatusCode::OK, "{applied}");
    assert_eq!(
        (&applied["state"], &applied["record"]["version"]),
        (&json!("off"), &json!("2.0.0"))
    );
    assert_eq!(applied["record"]["previous_pin"], shown["pin"]);
    fixture_copy(&dir, "fixture-life", |m| m["schema_version"] = json!(3))?;
    let (status, body) = update(&d, json!({ "apply": true })).await?;
    assert_eq!(
        (status, refusal(&body)),
        (StatusCode::UNPROCESSABLE_ENTITY, "incompatible")
    );

    // Roll back: refused while the folder does not hold the earlier files, then back to them.
    let rollback = "/api/plugins/fixture-life/rollback";
    let (status, body) = call(&d, Method::POST, rollback, None).await?;
    assert_eq!(
        (status, refusal(&body)),
        (StatusCode::CONFLICT, "review_changed")
    );
    fixture_copy(&dir, "fixture-life", |_| {})?;
    let (status, back) = call(&d, Method::POST, rollback, None).await?;
    assert_eq!(status, StatusCode::OK, "{back}");
    assert_eq!(
        (&back["record"]["pin"], &back["record"]["version"]),
        (&shown["pin"], &json!("1.0.0"))
    );
    assert_eq!(back["record"]["previous_pin"], applied["record"]["pin"]);

    // A code-only edit needs approval again: an empty diff, approved in one click.
    std::fs::write(dir.join("server.mjs"), "// edited\n")?;
    let changed = state_of(&list(&d).await?, "fixture-life");
    let reason = Some("files changed since approved".to_owned());
    assert_eq!(changed, Some((PluginState::NeedsApproval, reason)));
    let (_, edit) = update(&d, json!({ "apply": false })).await?;
    let empty = serde_json::to_value(flow_contracts::PluginTrustReview::default())?;
    assert_eq!(
        edit["diff"],
        json!({ "added": empty, "removed": empty, "widens": false })
    );
    let approve = json!({ "apply": true, "approved_review_hash": edit["review_hash"],
                          "expected_pin": edit["to_pin"],
                          "confirmed_notice_hash": edit["notice"]["notice_hash"] });
    for _ in 0..2 {
        // The second apply changes nothing and keeps the pin to roll back to.
        let (status, again) = update(&d, approve.clone()).await?;
        assert_eq!(
            (status, &again["state"]),
            (StatusCode::OK, &json!("off")),
            "{again}"
        );
        assert_eq!(again["record"]["previous_pin"], shown["pin"]);
    }

    // AC4: data usage per workspace; a flow attaching the plugin blocks the uninstall.
    let ws = std::fs::canonicalize(tmp.path())?.join("ws");
    let data_dir = ws.join(".prometheon/plugins/fixture-life");
    std::fs::create_dir_all(&data_dir)?;
    let project = json!({ "name": "Data", "description": "", "root_path": ws });
    let (status, project) = call(&d, Method::POST, "/api/projects", Some(project)).await?;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let project_id = project["id"]
        .as_str()
        .ok_or("project has no id")?
        .to_owned();
    let outside = tmp.path().join("outside.txt");
    std::fs::write(&outside, "the user's own file")?;
    std::fs::write(data_dir.join("index.bin"), [7u8; 10])?;
    let copy = ws.join(".prometheon/library/src_plugin_fixture-life");
    std::fs::create_dir_all(&copy)?;
    std::os::unix::fs::symlink(&outside, data_dir.join("link"))?;
    let settings = ws.join(".prometheon/settings.json");
    let ps = json!({ "plugins": { "fixture-life": { "enabled": true }, "other": { "enabled": false } },
                     "plugin_settings": { "fixture-life": {} } });
    std::fs::write(&settings, ps.to_string())?;
    let (status, usage) = call(
        &d,
        Method::GET,
        "/api/plugins/fixture-life/data-usage",
        None,
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{usage}");
    let link_len = std::fs::symlink_metadata(data_dir.join("link"))?.len();
    assert_eq!(usage, json!([{ "workspace": ws, "bytes": 10 + link_len }]));
    let mut flow = one_agent_flow(AgentId::from("agt_any"));
    if let Some(NodeKind::Agent { overrides, .. }) = flow.nodes.get_mut(1).map(|n| &mut n.kind) {
        *overrides = Some(serde_json::from_value(
            json!({ "plugins": { "fixture-life": {} } }),
        )?);
    }
    let (status, body) = call(
        &d,
        Method::POST,
        "/api/flows",
        Some(serde_json::to_value(&flow)?),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let uninstall = "/api/plugins/fixture-life?delete_data=true";
    let (status, body) = call(&d, Method::DELETE, uninstall, None).await?;
    assert_eq!(
        (status, refusal(&body)),
        (StatusCode::CONFLICT, "in_use"),
        "{body}"
    );
    assert_eq!(
        body["plugin_refusal"]["flows"],
        json!(["flw_plugin_legacy"])
    );
    let flow_uri = "/api/flows/flw_plugin_legacy";
    assert!(
        call(&d, Method::DELETE, flow_uri, None)
            .await?
            .0
            .is_success()
    );

    // A project agent that attaches the plugin, bound into a project flow: both block it.
    let ui_meta = serde_json::to_value(flow_contracts::AgentUiMetadata {
        plugins: Some(serde_json::from_value(json!({ "fixture-life": {} }))?),
        ..flow_contracts::AgentUiMetadata::default()
    })?;
    let agent = json!({ "project_id": project_id, "name": "Helper", "role": "Helper", "avatar_cas_hash": null,
        "runtime": { "runtime_kind": "cli_harness", "provider": "ClaudeCode", "model": "claude-sonnet-4-6",
            "effort": null, "system_prompt": "You help.", "main_prompt": "Do the task.",
            "tools": { "read": true, "edit": false, "shell": false, "web": false, "library_item_ids": [] } },
        "output_contract": { "kind": "any" },
        "budgets": { "timeout_secs": 30, "max_turns": null, "max_consults": null },
        "ui_meta": ui_meta });
    let (status, agent) = call(&d, Method::POST, "/api/agents", Some(agent)).await?;
    assert_eq!(status, StatusCode::CREATED, "{agent}");
    let agent_id = agent["id"].as_str().ok_or("agent has no id")?.to_owned();
    let binding = json!({ "slot_assignments": { "worker": agent_id } });
    let binding_uri = format!("/api/projects/{project_id}/flows/flw_single_agent");
    let (status, body) = call(&d, Method::PUT, &binding_uri, Some(binding)).await?;
    assert!(status.is_success(), "{status} {body}");
    let (status, body) = call(&d, Method::DELETE, uninstall, None).await?;
    assert_eq!(
        (status, refusal(&body)),
        (StatusCode::CONFLICT, "in_use"),
        "{body}"
    );
    assert_eq!(
        body["plugin_refusal"]["agents"],
        json!([agent_id]),
        "{body}"
    );
    let flows = body["plugin_refusal"]["flows"]
        .as_array()
        .ok_or("no flows")?;
    assert!(flows.contains(&json!("flw_single_agent")), "{body}");
    let unbind = json!({ "slot_assignments": {} });
    let (status, body) = call(&d, Method::PUT, &binding_uri, Some(unbind)).await?;
    assert!(status.is_success(), "{status} {body}");
    let agent_uri = format!("/api/agents/{agent_id}");
    let (status, body) = call(&d, Method::DELETE, &agent_uri, None).await?;
    assert!(status.is_success(), "{status} {body}");

    // A known project whose store cannot be read: refused, nothing removed, never skipped.
    let gone = std::fs::canonicalize(tmp.path())?.join("gone");
    std::fs::create_dir_all(&gone)?;
    let other = json!({ "name": "Gone", "description": "", "root_path": gone });
    let (status, other) = call(&d, Method::POST, "/api/projects", Some(other)).await?;
    assert_eq!(status, StatusCode::CREATED, "{other}");
    std::fs::remove_dir_all(&gone)?;
    let before = std::fs::read_to_string(&registry)?;
    let (status, body) = call(&d, Method::DELETE, uninstall, None).await?;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(
        body.to_string().contains(&gone.display().to_string()),
        "{body}"
    );
    assert_eq!(std::fs::read_to_string(&registry)?, before);
    assert!(data_dir.join("index.bin").exists());
    let other_uri = format!("/api/projects/{}", other["id"].as_str().ok_or("no id")?);
    let (status, body) = call(&d, Method::DELETE, &other_uri, None).await?;
    assert!(status.is_success(), "{status} {body}");

    // Uninstalled with its data: only the data folder goes, never what a symlink points to.
    assert_eq!(
        call(&d, Method::DELETE, uninstall, None).await?.0,
        StatusCode::NO_CONTENT
    );
    assert!(!data_dir.exists() && !copy.exists() && ws.join(".prometheon/plugins").is_dir());
    assert_eq!(std::fs::read_to_string(&outside)?, "the user's own file");
    let ps: Value = serde_json::from_str(&std::fs::read_to_string(&settings)?)?;
    assert_eq!(
        (&ps["plugins"], &ps["plugin_settings"]),
        (&json!({ "other": { "enabled": false } }), &Value::Null)
    );
    let registry = std::fs::read_to_string(&registry)?;
    assert!(!registry.contains("fixture-life"), "{registry}");
    d.shutdown().await;
    Ok(())
}
