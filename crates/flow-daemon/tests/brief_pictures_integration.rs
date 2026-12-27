#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! What a session's agents are told about its files (EPC-016 review, findings 2, 8 and 9), over
//! a fake Codex that keeps each prompt: a finished spec is the brief and never an attached file;
//! a picture, attached at launch or pasted as a `cas:` line, is handed over as its read-only
//! copy `<hash>.<ext>` in the run's media folder.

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
    AgentProfile, CliProviderDetector, FlowConfigFile, FlowEngineBackend, HarnessDetection,
    HarnessId, LoginState, Session, SessionStatus,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, agent_configs::persist_global_agent_profile_file_first,
    start_daemon_with_detector,
};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct FakeCli(&'static str, PathBuf);

#[async_trait]
impl CliProviderDetector for FakeCli {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new(self.0),
            installed: true,
            version: Some("1.0.0-fake".to_owned()),
            resolved_path: Some(self.1.clone()),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

async fn send(d: &RunningDaemon, method: Method, uri: &str, body: Body) -> TestResult<Value> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(body)?;
    let resp = d.router().oneshot(req).await?;
    let (status, bytes) = (resp.status(), to_bytes(resp.into_body(), 4 << 20).await?);
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    if !status.is_success() {
        return Err(format!("{uri}: {status} {value}").into());
    }
    Ok(value)
}

async fn ok(d: &RunningDaemon, method: Method, uri: &str, body: &Value) -> TestResult<Value> {
    send(d, method, uri, Body::from(serde_json::to_vec(body)?)).await
}

/// A daemon over a fake Codex that writes each prompt (arguments and stdin) to `logs/p.*` and
/// the picture files that exist at that moment to `logs/seen`, with one vision agent in a
/// one-step flow and a project at `ws`.
struct Bench {
    d: RunningDaemon,
    project_id: Value,
    logs: TempDir,
    _data: TempDir,
}

async fn bench(ws: &Path) -> TestResult<Bench> {
    bench_over(ws, "Codex", "codex").await
}

/// [`bench`] over the fake CLI `fake_as` (its `--provider`) standing in for the harness `harness`.
async fn bench_over(ws: &Path, harness: &'static str, fake_as: &str) -> TestResult<Bench> {
    let (data, logs) = (TempDir::new()?, TempDir::new()?);
    let fake = std::fs::canonicalize(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-cli-provider.mjs"),
    )?;
    let (fake, dir) = (fake.display(), logs.path().display());
    let shim = format!(
        "#!/bin/sh\n\
         case \" $* \" in *\" --version \"*|*\" -V \"*) exec node '{fake}' --provider {fake_as} \"$@\" ;; esac\n\
         input=$(cat)\n\
         pf=$(mktemp '{dir}/p.XXXXXX')\n\
         printf '%s\\n%s' \"$*\" \"$input\" > \"$pf\"\n\
         ls '{ws}'/.prometheon/runs/*/media/* 2>/dev/null >> '{dir}/seen' || true\n\
         export FAKE_CLI_NO_DELIVERABLE=1\n\
         printf '%s' \"$input\" | exec node '{fake}' --provider {fake_as} \"$@\"\n",
        ws = ws.display(),
    );
    let cli = logs.path().join("codex");
    std::fs::write(&cli, shim)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(support::accepted(config), Arc::new(FakeCli(harness, cli)))
        .await?;
    let catalog = json!({"schema_version": 1, "harnesses": {harness: {"harness_id": harness, "cli_models": [],
        "user_overrides": [{"id": "gpt-vision", "label": "Vision", "efforts": [], "supports_vision": true}],
        "removed_model_ids": []}}});
    ok(&d, Method::PUT, "/api/catalog", &catalog).await?;
    let agent: AgentProfile = serde_json::from_value(json!({
        "id": "agt_eye", "project_id": null, "name": "Eye", "role": "worker", "avatar_cas_hash": null,
        "runtime": {"runtime_kind": "cli_harness", "provider": harness, "model": "gpt-vision", "effort": null,
            "system_prompt": "", "main_prompt": "Look: {{brief}}", "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []}},
        "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null},
        "created_at_utc_ms": 1, "updated_at_utc_ms": 1,
    }))?;
    let registry = d.state().harness_registry.as_ref();
    persist_global_agent_profile_file_first(
        &d.state().db,
        data.path(),
        &agent,
        registry,
        false,
        None,
    )
    .await
    .map_err(|e| format!("{e:?}"))?;
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_eye", "name": "Eye", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "build", "order_index": 1, "title": "build", "description": "", "output_kind": "Any"}],
        "agents": [{"node_id": "a1", "label": "a1", "agent_id": "agt_eye", "turn_id": "build", "position": {"x": 1, "y": 0}}],
        "connections": [{"id": "e1", "from_node": "start", "from_port": "out", "to_node": "a1", "to_port": "prompt",
            "kind": "Forward", "interaction": "OutputHandoff"}],
        "inputs": [], "loops": [],
    }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
    ok(&d, Method::POST, "/api/flows", &graph).await?;
    let project = json!({"name": "P", "description": "", "root_path": ws});
    let project_id = ok(&d, Method::POST, "/api/projects", &project).await?["id"].clone();
    Ok(Bench {
        d,
        project_id,
        logs,
        _data: data,
    })
}

impl Bench {
    /// Starts a session with `extra` on top of the base request and waits for it to end.
    async fn run(&self, extra: Value) -> TestResult<Session> {
        let mut req = json!({"project_id": self.project_id, "flow_id": "flw_eye", "title": "t",
            "yolo_enabled": false, "turns": [], "max_rounds": 1});
        for (key, value) in extra.as_object().ok_or("extra")? {
            req[key] = value.clone();
        }
        let sid = ok(&self.d, Method::POST, "/api/sessions", &req).await?["id"]
            .as_str()
            .ok_or("no session id")?
            .to_owned();
        for _ in 0..300 {
            let uri = format!("/api/sessions/{sid}");
            let s: Session =
                serde_json::from_value(ok(&self.d, Method::GET, &uri, &Value::Null).await?)?;
            if !matches!(s.status, SessionStatus::Running | SessionStatus::Pausing) {
                return Ok(s);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err("the session never ended".into())
    }

    fn prompts(&self) -> TestResult<Vec<String>> {
        let mut prompts = Vec::new();
        for entry in std::fs::read_dir(self.logs.path())? {
            let path = entry?.path();
            let named_p = path.file_name().and_then(|n| n.to_str());
            if named_p.is_some_and(|n| n.starts_with("p.")) {
                prompts.push(std::fs::read_to_string(path)?);
            }
        }
        if prompts.is_empty() {
            return Err("the CLI was never called".into());
        }
        Ok(prompts)
    }
}

/// Finding 2: the daemon keeps a finished spec as `spec.md` among the launch's files, but that
/// copy is the brief itself: no agent is told a file is attached.
#[tokio::test]
async fn a_session_from_a_finished_spec_names_no_attached_file() -> TestResult {
    let ws = TempDir::new()?;
    let bench = bench(ws.path()).await?;
    let session = bench
        .run(json!({"brief": "# Spec\nShip the parser", "input_is_spec": true}))
        .await?;
    let files = (session.launch_snapshot.as_ref()).and_then(|s| s.attachments.clone());
    let names: Vec<_> = files.iter().flatten().map(|f| f.name.clone()).collect();
    assert_eq!(names, ["spec.md"], "the spec is still kept with the launch");
    for prompt in bench.prompts()? {
        assert!(prompt.contains("Ship the parser"), "{prompt}");
        assert!(!prompt.contains("## Attached"), "{prompt}");
    }
    bench.d.shutdown().await;
    Ok(())
}

/// Findings 8 and 9: a launch picture and a picture pasted into the brief reach a vision agent
/// the same way, as `<hash>.png` in the run's media folder, there when its CLI starts; an
/// address that names no stored picture stays as it is, and the stored brief keeps `cas:`.
#[tokio::test]
async fn pictures_reach_a_vision_agent_as_named_copies_in_the_runs_media_folder() -> TestResult {
    let ws = TempDir::new()?;
    let bench = bench(ws.path()).await?;
    let project = bench.project_id.as_str().ok_or("project id")?;
    let png = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDRpasted".to_vec();
    let upload = format!("/api/assets?project_id={project}");
    let pasted = send(&bench.d, Method::POST, &upload, Body::from(png)).await?["hash"]
        .as_str()
        .ok_or("no hash")?
        .to_owned();
    let (gone, text) = ("0".repeat(64), "ab".repeat(32));
    let launched =
        flow_engine::media_review::encode_base64(b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDRshot");
    let brief = format!("Match ![mock.png](cas:{pasted}) and ![gone](cas:{gone}), not cas:{text}");
    let attachments = json!([{"name": "shot.png", "path": format!("data:image/png;base64,{launched}"), "kind": "Image"}]);
    let session = bench
        .run(json!({"brief": brief, "attachments": attachments}))
        .await?;
    assert_eq!(session.brief, brief, "the stored brief keeps its addresses");
    let files = (session.launch_snapshot.as_ref()).and_then(|s| s.attachments.clone());
    let shot = (files.iter().flatten().find(|f| f.name == "shot.png"))
        .and_then(|f| f.hash.clone())
        .ok_or("no launch picture")?;

    let media = format!(
        "{}/.prometheon/runs/",
        std::fs::canonicalize(ws.path())?.display()
    );
    let raw_media = format!("{}/.prometheon/runs/", ws.path().display());
    for prompt in bench.prompts()? {
        for (name, hash) in [("mock.png", pasted.as_str()), ("shot.png", shot.as_str())] {
            let line = format!("![{name}](");
            let at = prompt
                .find(&line)
                .ok_or_else(|| format!("{name}: {prompt}"))?;
            let path = &prompt[at + line.len()..];
            assert!(
                path.starts_with(&media) || path.starts_with(&raw_media),
                "{name}: {prompt}"
            );
            let file = format!("/media/{hash}.png)");
            assert!(
                path.split(')')
                    .next()
                    .is_some_and(|p| format!("{p})").ends_with(&file)),
                "{prompt}"
            );
            assert!(!prompt.contains(&format!("cas:{hash}")), "{prompt}");
        }
        assert!(prompt.contains(&format!("![gone](cas:{gone})")), "{prompt}");
        assert!(prompt.contains(&format!("not cas:{text}")), "{prompt}");
        assert!(
            !prompt.contains("assets/blobs"),
            "no extensionless CAS path: {prompt}"
        );
    }
    let seen = std::fs::read_to_string(bench.logs.path().join("seen"))?;
    for hash in [&pasted, &shot.to_string()] {
        assert!(seen.contains(&format!("/media/{hash}.png")), "{seen}");
    }
    bench.d.shutdown().await;
    Ok(())
}

/// Fix check, defect 1: a pasted picture never fails a node. Claude cannot keep a folder whose
/// path holds "(" read-only, so the picture line stays `cas:`, the log says why and the CLI runs.
#[tokio::test]
async fn a_picture_a_cli_cannot_keep_read_only_stays_a_cas_line_and_the_step_runs() -> TestResult {
    let root = TempDir::new()?;
    let ws = root.path().join("app (v2)");
    std::fs::create_dir(&ws)?;
    let bench = bench_over(&ws, "ClaudeCode", "claude").await?;
    let project = bench.project_id.as_str().ok_or("project id")?;
    let png = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDRpasted".to_vec();
    let upload = format!("/api/assets?project_id={project}");
    let pasted = send(&bench.d, Method::POST, &upload, Body::from(png)).await?["hash"]
        .as_str()
        .ok_or("no hash")?
        .to_owned();
    let line = format!("![mock.png](cas:{pasted})");
    let session = bench
        .run(json!({"brief": format!("Match {line} now")}))
        .await?;
    assert_eq!(session.status, SessionStatus::Completed, "{session:?}");
    for prompt in bench.prompts()? {
        assert!(prompt.contains(&line), "{prompt}");
    }
    let said = "Pictures not handed over: Claude Code cannot keep";
    assert!(file_under_holds(&ws.join(".prometheon"), said.as_bytes())?);
    bench.d.shutdown().await;
    Ok(())
}

/// Whether a file under `dir` holds `needle`.
fn file_under_holds(dir: &Path, needle: &[u8]) -> TestResult<bool> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        let found = if path.is_dir() {
            file_under_holds(&path, needle)?
        } else {
            let bytes = std::fs::read(&path).unwrap_or_default();
            bytes.windows(needle.len()).any(|w| w == needle)
        };
        if found {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Fix check, defect 2: the bytes decide. A launch file the browser calls an image but that is
/// no PNG, JPEG, GIF or WebP is named under "Attached files", never as a picture line.
#[tokio::test]
async fn a_launch_file_that_is_no_picture_is_named_as_an_attached_file() -> TestResult {
    let ws = TempDir::new()?;
    let bench = bench(ws.path()).await?;
    let svg =
        flow_engine::media_review::encode_base64(b"<svg xmlns='http://www.w3.org/2000/svg'/>");
    let attachments = json!([{"name": "logo.svg", "path": format!("data:image/svg+xml;base64,{svg}"), "kind": "Image"}]);
    bench
        .run(json!({"brief": "Use the logo", "attachments": attachments}))
        .await?;
    for prompt in bench.prompts()? {
        assert!(prompt.contains("## Attached files\n- logo.svg"), "{prompt}");
        assert!(!prompt.contains("## Attached pictures"), "{prompt}");
    }
    bench.d.shutdown().await;
    Ok(())
}
