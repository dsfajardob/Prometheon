#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! A step's run still going when its session driver is rebuilt, in a Git workspace, over a
//! fake CLI that waits for a file: the commit its branch stood at is kept on its checkpoint
//! when it starts, so its work goes on the session branch after the rebuild; a checkpoint
//! written before that commit was kept is refused as before (CHANGES-03B).

mod support;

use std::{os::unix::fs::PermissionsExt, path::Path, sync::Arc, time::Duration};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_contracts::{
    CardExecutionState, CliProviderDetector, FlowConfigFile, FlowEngineBackend, HarnessDetection,
    HarnessId, LoginState, Session, SessionCheckpoint, SessionId,
};
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon_with_detector};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const REFUSAL: &str = "The commit this run started from was not kept across a restart";

struct FakeHermes(std::path::PathBuf);

#[async_trait]
impl CliProviderDetector for FakeHermes {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("Hermes"),
            version: Some("1.0.0-fake".to_owned()),
            checked_versions: None,
            checked_version_notice: None,
            installed: true,
            login: LoginState::SignedIn,
            resolved_path: Some(self.0.clone()),
        }]
    }
}

async fn send(d: &RunningDaemon, m: Method, uri: &str, body: Value) -> TestResult<Value> {
    let req = Request::builder()
        .method(m)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = d.router().oneshot(req).await?;
    let (status, bytes) = (resp.status(), to_bytes(resp.into_body(), 4 << 20).await?);
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    if !status.is_success() {
        return Err(format!("{uri}: {status} {body}").into());
    }
    Ok(body)
}

fn git(dir: &Path, args: &[&str]) -> TestResult<String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=T", "-c", "user.email=t@x.invalid"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::null())
        .output()?;
    if !out.status.success() {
        return Err(format!("git {args:?}: {out:?}").into());
    }
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

/// The fake CLI waits (at most 30 s) for `<root>/release`, then writes `out.txt` in its folder.
fn fake_cli(root: &Path) -> TestResult<std::path::PathBuf> {
    let (cli, r) = (root.join("hermes"), root.display());
    let script = format!(
        "#!/bin/sh\ni=0\nwhile [ ! -f '{r}/release' ]; do\n  i=$((i+1)); [ $i -gt 600 ] && exit 1\n  sleep 0.05\ndone\nprintf 'work\\n' > out.txt\necho done\n"
    );
    std::fs::write(&cli, script)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    Ok(cli)
}

/// The attempt of the one step once `done` says so, polled for at most 40 s.
async fn wait_checkpoint(
    store: &flow_daemon::WorkspaceStore,
    sid: &SessionId,
    done: impl Fn(&SessionCheckpoint) -> bool,
) -> TestResult<SessionCheckpoint> {
    for _ in 0..400 {
        let all = store.db().list_checkpoints(sid).await?;
        if let Some(cp) = all.into_iter().find(|cp| done(cp)) {
            return Ok(cp);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err("the step's attempt never got there".into())
}

/// `(checkpoint read as written before this task, work on the branch)`: with its start commit
/// kept the rebuilt driver puts the run's work on the session branch; without it the success is
/// refused with today's sentence and the branch stays where it was.
#[tokio::test]
async fn a_run_going_through_a_driver_rebuild_puts_its_work_on_its_branch() -> TestResult {
    for (older, kept) in [(false, true), (true, false)] {
        let tmp = tempfile::TempDir::new()?;
        let root = std::fs::canonicalize(tmp.path())?;
        let ws = root.join("ws");
        std::fs::create_dir_all(&ws)?;
        git(&ws, &["init", "-q", "-b", "main"])?;
        git(&ws, &["commit", "-q", "--allow-empty", "-m", "base"])?;
        let base = git(&ws, &["rev-parse", "HEAD"])?;
        let config = DaemonConfig {
            data_dir: root.join("data"),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        };
        let detector = Arc::new(FakeHermes(fake_cli(&root)?));
        let d = start_daemon_with_detector(support::accepted(config), detector).await?;
        let outcome = async {
            let req = json!({"name": "P", "description": "", "root_path": ws});
            let project = send(&d, Method::POST, "/api/projects", req).await?;
            let tools = json!({"read": true, "edit": true, "shell": false, "web": false, "library_item_ids": []});
            let profile = json!({"project_id": null, "name": "Restart worker", "role": "Worker", "avatar_cas_hash": null,
                "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null, "system_prompt": "", "main_prompt": "WORK", "tools": tools},
                "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null}, "ui_meta": null, "loop_guard": null});
            let agent = send(&d, Method::POST, "/api/agents", profile).await?;
            let flow: FlowConfigFile = serde_json::from_value(json!({
                "schema_version": 1, "flow_id": "flw_restart", "name": "restart", "description": "", "is_template": false, "engine_class": "TurnRoundFlowEngine",
                "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
                "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
                "turns": [{"id": "work", "order_index": 1, "title": "work", "description": "", "output_kind": "Text"}],
                "agents": [{"node_id": "n_work", "label": "n_work", "agent_id": agent["id"], "turn_id": "work", "output_kind": "Text", "position": {"x": 1, "y": 0}}],
                "inputs": [], "loops": [],
                "connections": [{"id": "c1", "from_node": "start", "from_port": "out", "to_node": "n_work", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}],
            }))?;
            let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
            send(&d, Method::POST, "/api/flows", graph).await?;
            let req = json!({"project_id": project["id"], "flow_id": "flw_restart", "title": "r", "brief": "Goal", "yolo_enabled": false, "turns": [], "delivery_policy": "Manual"});
            let sid = send(&d, Method::POST, "/api/sessions", req).await?["id"]
                .as_str()
                .ok_or("no session id")?
                .to_owned();
            let sid = SessionId::new(sid);
            let store = d.state().workspaces.open(&ws).await?;
            let running = |cp: &SessionCheckpoint| {
                cp.state == CardExecutionState::Running && cp.run_id.is_some()
            };
            let mut cp = wait_checkpoint(&store, &sid, running).await?;
            // The start commit is written with the attempt when its run starts: the session
            // branch's head then, a commit id and nothing else.
            assert_eq!(cp.base_sha.as_deref(), Some(base.as_str()), "{cp:?}");
            if older {
                cp.base_sha = None;
                store.db().save_checkpoint(&cp).await?;
            }
            let runs = Arc::clone(&d.state().run_manager);
            let rebuilt = d.state().session_drivers.rebuild(Arc::clone(&store), runs, sid.clone());
            rebuilt.await;
            std::fs::write(root.join("release"), "")?;
            let ended = |cp: &SessionCheckpoint| {
                matches!(cp.state, CardExecutionState::Succeeded | CardExecutionState::Failed)
            };
            let cp = wait_checkpoint(&store, &sid, ended).await?;
            let uri = format!("/api/sessions/{sid}");
            let s: Session = serde_json::from_value(send(&d, Method::GET, &uri, Value::Null).await?)?;
            Ok::<_, Box<dyn std::error::Error>>((cp, s))
        }
        .await;
        d.shutdown().await;
        let (cp, s) = outcome?;
        let activity: Vec<&str> = (s.turns.iter().flat_map(|t| &t.activity))
            .map(|a| a.text.as_str())
            .collect();
        let refused = activity.iter().any(|a| a.contains(REFUSAL));
        assert_eq!(refused, !kept, "older {older}: {activity:?}");
        let branch = git(
            &ws,
            &[
                "branch",
                "--list",
                "--format=%(refname:short)",
                "prometheon/session-*",
            ],
        )?;
        let on_branch = git(&ws, &["show", &format!("{branch}:out.txt")]).ok();
        if kept {
            assert_eq!(
                cp.state,
                CardExecutionState::Succeeded,
                "{cp:?} {activity:?}"
            );
            assert_eq!(on_branch.as_deref(), Some("work"));
        } else {
            assert_eq!(cp.state, CardExecutionState::Failed, "{cp:?}");
            assert!(
                cp.error.as_deref().is_some_and(|e| e.contains(REFUSAL)),
                "{cp:?}"
            );
            assert_eq!(
                (on_branch, git(&ws, &["rev-parse", &branch])?),
                (None, base.clone())
            );
        }
        // The person's own branch is as it was.
        assert_eq!(git(&ws, &["rev-parse", "main"])?, base);
    }
    Ok(())
}
