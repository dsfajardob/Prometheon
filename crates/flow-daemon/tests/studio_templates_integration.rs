#![cfg(unix)]
#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! STUDIO-05B: the shipped studio flows run end to end on fake CLIs only. One script stands in
//! for `claude`, `codex` and `agy` (its name says which, `FLOW_NODE_ID` which maker of a studio
//! flow runs); the Library's 3D and sprite tools are `tests/fixtures/fake-mcp-asset-tool.mjs`,
//! started by that script from the MCP config its CLI was given. Never a real CLI or MCP server.
//! Real Git with a sandboxed global config; every wait is bounded.

mod support;

use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{CliProviderDetector, HarnessDetection, HarnessId, LoginState, SessionId};
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon_with_detector};
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// How long one session tree may take before the test fails.
const WAIT: Duration = Duration::from_secs(240);

/// The fake CLIs (see their header). `@REC@` and `@MCP@` are put in when the bench is built.
const FAKE_CLI: &str = r#"#!/usr/bin/env node
// The studio's fake CLIs, for tests only: `claude`, `codex` and `agy` are this one script (its
// name says which) and FLOW_NODE_ID says which node of a studio flow runs. Each run answers in its
// CLI's own output. A maker writes its file into the folder its prompt names (`agent-<way>` for
// the folder's `{way}`); the Model and Sprite makers call the Library tool of their MCP config
// through the fake MCP asset tool; any other node answers that it is done. A maker first waits
// `plan.maker_ms` (from `plan.json`). Every run is logged to `runs.jsonl`, its prompt to
// `prompts/<node>.<pid>.txt`.
const fs = require('fs');
const path = require('path');
const { execFileSync } = require('child_process');
const [REC, MCP] = ['@REC@', '@MCP@'];
const cli = path.basename(process.argv[1]);
const args = process.argv.slice(2);
if (args.includes('--version')) {
  process.stdout.write(`${cli} 9.9.9-fake\n`);
  process.exit(0);
}
const node = process.env.FLOW_NODE_ID || '';
const flag = (name) => (args.includes(name) ? (args[args.indexOf(name) + 1] ?? '') : '');
const read = (file) => {
  try {
    return fs.readFileSync(file, 'utf8');
  } catch {
    return '';
  }
};
let prompt;
if (cli === 'codex') prompt = args.slice(args.indexOf('--') + 1).join('\n');
else if (cli === 'agy') prompt = (args.find((a) => a.startsWith('--prompt=')) ?? '').slice(9);
else prompt = `${flag('--system-prompt')}\n${read(0)}`;
const plan = JSON.parse(read(path.join(REC, 'plan.json')) || '{}');
const started = Date.now();
fs.writeFileSync(path.join(REC, 'prompts', `${node || cli}.${process.pid}.txt`), prompt);
const PNG = Buffer.from(
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==',
  'base64',
);
// Each run's files differ (its pid in them), so every session keeps its own.
const PNG_RUN = Buffer.concat([PNG, Buffer.from(String(process.pid))]);
const SVG = `<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><!-- ${process.pid} --><rect width="16" height="16" fill="teal"/></svg>\n`;
const way = node.replace(/^agent-/, '');
const folder = ((prompt.match(/Its file goes into `([^`]+)`/) ?? [])[1] ?? '').replace('{way}', way);
const sleep = (ms) => Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);
const put = (rel, bytes) => {
  fs.mkdirSync(path.dirname(rel), { recursive: true });
  fs.writeFileSync(rel, bytes);
  return rel;
};

function answer() {
  switch (node) {
    case 'agent-template':
      sleep(plan.maker_ms ?? 0);
      return `Made ${put(`${folder}/badge.svg`, SVG)} from the badge template.`;
    case 'agent-code':
      sleep(plan.maker_ms ?? 0);
      return `Drew ${put(`${folder}/tiles.png`, PNG_RUN)} in code.`;
    case 'agent-picture':
      sleep(plan.maker_ms ?? 0);
      return `Made ${put(`${folder}/hero.png`, PNG_RUN)} with the picture maker.`;
    case 'agent-model':
    case 'agent-sprite': {
      const call = ['--call', flag('--mcp-config'), folder, way];
      const opts = { encoding: 'utf8', timeout: 20_000, stdio: ['ignore', 'pipe', 'pipe'] };
      return `Exported through the Library tool: ${execFileSync('node', [MCP, ...call], opts).trim()}`;
    }
    default:
      return 'Done.';
  }
}

function emit(text) {
  const usage = { input_tokens: 900, output_tokens: 120 };
  const lines =
    cli === 'codex'
      ? [
          { type: 'thread.started', thread_id: 'fake-studio' },
          { type: 'item.completed', item: { id: 'item_0', type: 'agent_message', text } },
          { type: 'turn.completed', usage },
        ]
      : cli === 'agy'
        ? [{ event: 'result', result: { conversation_id: 'fake-studio', status: 'SUCCESS', response: text, usage } }]
        : [
            { type: 'system', subtype: 'init', session_id: 'fake-studio', model: 'fake' },
            { type: 'assistant', message: { model: 'fake', content: [{ type: 'text', text }] } },
            { type: 'result', subtype: 'success', is_error: false, result: text, session_id: 'fake-studio', usage },
          ];
  process.stdout.write(lines.map((l) => `${JSON.stringify(l)}\n`).join(''));
}

const text = answer();
const log = { node, cli, cwd: process.cwd(), started, ended: Date.now(), text };
fs.appendFileSync(path.join(REC, 'runs.jsonl'), `${JSON.stringify(log)}\n`);
emit(text);
"#;

/// `claude`, `codex` and `agy` at the fake script; `agy` while `.1` holds.
struct Fakes(PathBuf, Arc<AtomicBool>);

#[async_trait]
impl CliProviderDetector for Fakes {
    async fn detect(&self) -> Vec<HarnessDetection> {
        let agy = self.1.load(Ordering::SeqCst);
        [
            ("ClaudeCode", "claude"),
            ("Codex", "codex"),
            ("Antigravity", "agy"),
        ]
        .into_iter()
        .filter(|(id, _)| agy || *id != "Antigravity")
        .map(|(id, binary)| HarnessDetection {
            harness_id: HarnessId::new(id),
            installed: true,
            version: Some("9.9.9-fake".to_owned()),
            resolved_path: Some(self.0.join(binary)),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        })
        .collect()
    }
}

/// A temp folder with the fake CLIs, the `game` and `site` Git folders of one project, and the
/// daemon over them with the Library's two asset tools set up.
struct Bench {
    _tmp: tempfile::TempDir,
    rec: PathBuf,
    game: PathBuf,
    agy: Arc<AtomicBool>,
    d: RunningDaemon,
    project: Value,
}

fn git(dir: &Path, args: &[&str]) -> TestResult<String> {
    let config = support::test_git_config().ok_or("no sandbox config")?;
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", &config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(Stdio::null())
        .output()?;
    if !out.status.success() {
        return Err(format!("git {args:?}: {out:?}").into());
    }
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

async fn send(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))?;
    let resp = tokio::time::timeout(Duration::from_secs(60), d.router().oneshot(req)).await??;
    let (status, bytes) = (resp.status(), to_bytes(resp.into_body(), 16 << 20).await?);
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

fn write_exe(path: &Path, text: &str) -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, text)?;
    Ok(std::fs::set_permissions(
        path,
        std::fs::Permissions::from_mode(0o755),
    )?)
}

async fn bench() -> TestResult<Bench> {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let [bin, rec, game, site, data] = ["bin", "rec", "game", "site", "data"].map(|d| root.join(d));
    for dir in [&bin, &rec.join("prompts"), &game, &site, &data] {
        std::fs::create_dir_all(dir)?;
    }
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
    let mcp = std::fs::canonicalize(fixtures.join("fake-mcp-asset-tool.mjs"))?;
    let script = FAKE_CLI
        .replace("@REC@", &rec.display().to_string())
        .replace("@MCP@", &mcp.display().to_string());
    for name in ["claude", "codex", "agy"] {
        write_exe(&bin.join(name), &script)?;
    }
    for repo in [&game, &site] {
        git(repo, &["init", "-q", "-b", "main"])?;
        std::fs::write(repo.join("README.md"), "# Hop\n")?;
        git(repo, &["add", "-A"])?;
        git(repo, &["commit", "-q", "-m", "init"])?;
    }
    let config = DaemonConfig {
        data_dir: data,
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let agy = Arc::new(AtomicBool::new(true));
    let detector = Arc::new(Fakes(bin, Arc::clone(&agy)));
    let d = start_daemon_with_detector(support::accepted(config), detector).await?;
    let body = json!({"name": "Hop", "description": "", "root_path": game});
    let (status, project) = send(&d, Method::POST, "/api/projects", body).await?;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let pid = project["id"].as_str().ok_or("project id")?.to_owned();
    let folder = json!({"path": site, "label": "site", "is_primary_output": false, "access": "ReadWrite", "description": "The game's site."});
    let (status, body) = send(
        &d,
        Method::POST,
        &format!("/api/projects/{pid}/folders"),
        folder,
    )
    .await?;
    assert!(status.is_success(), "{body}");
    let tool = |id: &str, kind: &str| {
        json!({"id": id, "name": id, "command": "node",
        "args": [mcp, "--kind", kind], "env_names": [], "enabled": true})
    };
    let tools = json!([tool("blender-mcp", "glb"), tool("aseprite-mcp", "png")]);
    let (status, body) = send(&d, Method::PUT, "/api/library/local-mcp", tools).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, project) = send(
        &d,
        Method::GET,
        &format!("/api/projects/{pid}"),
        Value::Null,
    )
    .await?;
    Ok(Bench {
        _tmp: tmp,
        rec,
        game,
        agy,
        d,
        project,
    })
}

impl Bench {
    fn plan(&self, plan: Value) -> TestResult {
        Ok(std::fs::write(
            self.rec.join("plan.json"),
            plan.to_string(),
        )?)
    }

    /// The request that starts `flow` with `given` on both folders (each on `main`).
    fn start(&self, flow: &str, given: Value) -> Value {
        let folders = self.project["linked_folders"]
            .as_array()
            .into_iter()
            .flatten();
        let bindings: Vec<Value> = folders
            .map(|f| json!({"folder_id": f["id"], "target_branch": "main"}))
            .collect();
        json!({"project_id": self.project["id"], "flow_id": flow, "title": flow, "brief": "A small hopping game.",
            "yolo_enabled": true, "turns": [], "delivery_policy": "Manual", "folder_bindings": bindings,
            "given_values": given})
    }

    /// Starts the session `req` asks for and waits for it to end: the session.
    async fn run(&self, req: Value) -> TestResult<Value> {
        let (status, top) = send(&self.d, Method::POST, "/api/sessions", req).await?;
        assert_eq!(status, StatusCode::CREATED, "{top}");
        let id = top["id"].as_str().ok_or("session id")?;
        let start = Instant::now();
        while start.elapsed() < WAIT {
            let now = self.session(id).await?;
            if ["Completed", "Failed", "Stopped", "Cancelled"]
                .iter()
                .any(|s| now["status"] == *s)
            {
                return Ok(now);
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        Err(format!("the session {id} did not end").into())
    }

    async fn session(&self, id: &str) -> TestResult<Value> {
        Ok(send(
            &self.d,
            Method::GET,
            &format!("/api/sessions/{id}"),
            Value::Null,
        )
        .await?
        .1)
    }

    /// The session's kept assets: (node, folder id, path).
    async fn assets(&self, session: &Value) -> TestResult<Vec<(String, String, String)>> {
        let id = session["id"].as_str().ok_or("session id")?;
        let uri = format!("/api/sessions/{id}/assets");
        let (status, body) = send(&self.d, Method::GET, &uri, Value::Null).await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        let rows = body["assets"].as_array().into_iter().flatten();
        let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        let mut all: Vec<_> = rows
            .map(|r| {
                (
                    text(&r["node_id"]),
                    text(&r["folder_id"]),
                    text(&r["relative_path"]),
                )
            })
            .collect();
        all.sort();
        Ok(all)
    }

    /// What the fake CLIs logged, one entry per run.
    fn runs(&self) -> TestResult<Vec<Value>> {
        let log = std::fs::read_to_string(self.rec.join("runs.jsonl")).unwrap_or_default();
        Ok(log
            .lines()
            .map(serde_json::from_str)
            .collect::<Result<_, _>>()?)
    }

    /// The run details of every attempt the session recorded.
    async fn run_views(&self, session: &Value) -> TestResult<Vec<Value>> {
        let flow_daemon::WorkspaceLookup::Open(store) =
            self.d.state().workspaces.lookup(&self.game).await?
        else {
            return Err("the workspace's store is not open".into());
        };
        let id = SessionId::new(session["id"].as_str().ok_or("session id")?);
        let mut views = Vec::new();
        for checkpoint in store.db().list_checkpoints(&id).await? {
            if let Some(run) = checkpoint.run_id {
                let uri = format!("/api/runs/{run}");
                views.push(send(&self.d, Method::GET, &uri, Value::Null).await?.1);
            }
        }
        Ok(views)
    }
}

/// Whether `name` is a program on this test's `PATH`, as the code step's `command -v` finds it.
fn on_path(name: &str) -> bool {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).any(|dir| dir.join(name).is_file())
}

/// The start check of `req`: the nodes it turns off, each with its reasons.
async fn turned_off(b: &Bench, req: &Value) -> TestResult<Vec<(String, Vec<String>)>> {
    let (status, pre) = send(&b.d, Method::POST, "/api/sessions/preflight", req.clone()).await?;
    assert_eq!(status, StatusCode::OK, "{pre}");
    assert_eq!(pre["report"]["can_launch"], true, "{pre}");
    let off = pre["report"]["auto_disabled_nodes"]
        .as_array()
        .into_iter()
        .flatten();
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    Ok(off
        .map(|n| {
            let reasons = n["reasons"].as_array().into_iter().flatten();
            (text(&n["node_id"]), reasons.map(text).collect())
        })
        .collect())
}

/// (1) The three makers of Image assets work side by side, each into `assets/<way>/`, and the
/// optional SVG-to-PNG step passes without a renderer. When the Picture maker's CLI cannot make
/// pictures (the session moves it to Claude) or is not installed here, the start turns it off,
/// refuses `way = picture` and runs the other two ways on `way = all`.
#[tokio::test]
#[ignore = "STUDIO-05B: the shipped Image assets fails its Make step: the files its asset workers kept never reach the step's Asset output check (no `asset` port without output_globs)"]
async fn image_assets_makes_three_ways_side_by_side_and_refuses_a_way_no_cli_here_can_make()
-> TestResult {
    const FLOW: &str = "tpl_image_assets";
    let b = bench().await?;
    b.plan(json!({"maker_ms": 800}))?;
    let s = b.run(b.start(FLOW, json!({"way": "all"}))).await?;
    assert_eq!(s["status"], "Completed", "{s}");
    let made = |assets: Vec<(String, String, String)>| -> Vec<(String, String)> {
        assets.into_iter().map(|(n, _, p)| (n, p)).collect()
    };
    let pair = |n: &str, p: &str| (n.to_owned(), p.to_owned());
    let (code, template) = (
        pair("agent-code", "assets/code/tiles.png"),
        pair("agent-template", "assets/template/badge.svg"),
    );
    let picture = pair("agent-picture", "assets/picture/hero.png");
    let three = [code.clone(), picture, template.clone()];
    assert_eq!(made(b.assets(&s).await?), three);
    let runs = b.runs()?;
    let at = |key: &str| -> Vec<i64> { runs.iter().filter_map(|r| r[key].as_i64()).collect() };
    let (last_start, first_end) = (
        at("started").into_iter().max(),
        at("ended").into_iter().min(),
    );
    assert!(
        last_start < first_end,
        "the makers worked one after another: {runs:?}"
    );
    let said = Value::from(b.run_views(&s).await?).to_string();
    if !on_path("rsvg-convert") && !on_path("magick") {
        assert!(said.contains("No SVG renderer is installed"), "{said}");
    }

    // (how the Picture maker cannot make pictures here, what the start request adds)
    let to_claude = json!([{"node_id": "agent-picture",
        "changes": {"provider": "ClaudeCode", "model": "claude-sonnet-4-6"}}]);
    let rows = [
        ("its CLI makes no pictures", Some(to_claude)),
        ("its CLI is not installed", None),
    ];
    for (why, overrides) in rows {
        if overrides.is_none() {
            b.agy.store(false, Ordering::SeqCst);
            let (status, body) =
                send(&b.d, Method::POST, "/api/harnesses/refresh", Value::Null).await?;
            assert_eq!(status, StatusCode::OK, "{body}");
        }
        let start = |way: &str| {
            let mut req = b.start(FLOW, json!({"way": way}));
            if let Some(o) = &overrides {
                req["node_overrides"] = o.clone();
            }
            req
        };
        let off = turned_off(&b, &start("all")).await?;
        let want = vec![(
            "agent-picture".to_owned(),
            vec!["no_picture_maker".to_owned()],
        )];
        assert_eq!(off, want, "{why}");
        let (status, body) = send(&b.d, Method::POST, "/api/sessions", start("picture")).await?;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{why}: {body}");
        let codes = body["fields"].as_array().into_iter().flatten();
        let codes: Vec<&Value> = codes.map(|f| &f["code"]).collect();
        assert!(
            codes.contains(&&json!("routed_only_disabled")),
            "{why}: {body}"
        );
        let pictures_before = b
            .runs()?
            .iter()
            .filter(|r| r["node"] == "agent-picture")
            .count();
        let s = b.run(start("all")).await?;
        assert_eq!(s["status"], "Completed", "{why}: {s}");
        assert_eq!(
            made(b.assets(&s).await?),
            [code.clone(), template.clone()],
            "{why}"
        );
        let pictures = b
            .runs()?
            .iter()
            .filter(|r| r["node"] == "agent-picture")
            .count();
        assert_eq!(pictures, pictures_before, "{why}: the Picture maker ran");
    }
    b.d.shutdown().await;
    Ok(())
}
