#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Builder chat with no agent picked runs on the default CLI (DEFAULTS-01, D-064, D-065).
//! Fake `claude` and `pi` scripts only: each logs its arguments and prints one JSON line.

mod support;

use std::{path::Path, sync::Arc};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_contracts::{CliProviderDetector, HarnessDetection, HarnessId, LoginState};
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon_with_detector};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
/// Default CLI to set, request agent field, expected status, fake that runs, check on its args.
type Case = (
    Option<Value>,
    Option<Value>,
    u16,
    &'static str,
    &'static str,
);
const CHILD_ENV: &str = "PROMETHEON_DEFAULT_CLI_CHILD";
const LOG_ENV: &str = "PROMETHEON_DEFAULT_CLI_LOGS";

/// Claude Code and Pi are installed in `.0`; Codex is not.
struct TwoInstalled(std::path::PathBuf);

#[async_trait]
impl CliProviderDetector for TwoInstalled {
    async fn detect(&self) -> Vec<HarnessDetection> {
        [("ClaudeCode", "claude"), ("Pi", "pi")]
            .into_iter()
            .map(|(id, bin)| HarnessDetection {
                harness_id: HarnessId::new(id),
                installed: true,
                resolved_path: Some(self.0.join("detected").join(bin)),
                version: Some("1.0.0-fake".to_owned()),
                login: LoginState::Unknown,
                checked_versions: None,
                checked_version_notice: None,
            })
            .collect()
    }
}

async fn call(d: &RunningDaemon, m: Method, uri: &str, body: Value) -> TestResult<(u16, Value)> {
    let req = Request::builder()
        .method(m)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = d.router().oneshot(req).await?;
    let status = resp.status().as_u16();
    let bytes = to_bytes(resp.into_body(), 4 * 1024 * 1024).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

/// The arguments of every run of one fake CLI, one entry per run.
fn runs(logs: &Path, bin: &str) -> Vec<String> {
    std::fs::read_to_string(logs.join(format!("{bin}.log")))
        .unwrap_or_default()
        .split("---RUN---\n")
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

#[tokio::test]
async fn builder_runs_on_the_default_cli_when_no_agent_is_picked() -> TestResult {
    if std::env::var_os(CHILD_ENV).is_some() {
        return run_child().await;
    }
    let tmp = TempDir::new()?;
    // The fakes detection found, and a copy of each first on PATH that logs elsewhere: the
    // builder runs only the detected ones.
    let (bin, detected) = (tmp.path().join("bin"), tmp.path().join("detected"));
    std::fs::create_dir_all(&bin)?;
    std::fs::create_dir_all(&detected)?;
    #[cfg(unix)]
    for (name, line) in [
        (
            "claude",
            r#"{"type":"result","session_id":"conv-claude","result":"claude ok"}"#,
        ),
        ("pi", r#"{"type":"session","id":"pi-sess"}"#),
    ] {
        use std::os::unix::fs::PermissionsExt;
        for (dir, log) in [
            (&detected, format!("{name}.log")),
            (&bin, "on-path.log".to_owned()),
        ] {
            let path = dir.join(name);
            let log = tmp.path().join(log);
            let script = format!(
                "#!/bin/sh\ncat >/dev/null\n{{ echo '---RUN---'; printf '%s ' \"$@\"; echo; }} >> '{}'\necho '{line}'\n",
                log.display()
            );
            std::fs::write(&path, script)?;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
        }
    }
    let path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    )))?;
    let out = std::process::Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            "builder_runs_on_the_default_cli_when_no_agent_is_picked",
            "--nocapture",
        ])
        .env("PATH", path)
        .env(CHILD_ENV, "1")
        .env(LOG_ENV, tmp.path())
        .stdin(std::process::Stdio::null())
        .output()?;
    assert!(
        out.status.success(),
        "child failed:\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(())
}

async fn run_child() -> TestResult {
    let logs = std::path::PathBuf::from(std::env::var_os(LOG_ENV).ok_or("missing log dir")?);
    let tmp = TempDir::new()?;
    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(&ws)?;
    let config = DaemonConfig {
        data_dir: tmp.path().join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(
        support::accepted(config),
        Arc::new(TwoInstalled(logs.clone())),
    )
    .await?;
    let (_, project) = call(
        &d,
        Method::POST,
        "/api/projects",
        json!({ "name": "P", "description": "", "root_path": ws }),
    )
    .await?;
    let (st, chat) = call(
        &d,
        Method::POST,
        "/api/builder/chats",
        json!({ "title": "C", "project_id": project["id"] }),
    )
    .await?;
    assert_eq!(st, 201, "{chat}");
    let chat_uri = format!(
        "/api/builder/chats/{}",
        chat["chat"]["id"].as_str().ok_or("chat id")?
    );
    let msgs = format!("{chat_uri}/messages");
    let (_, agent) = call(&d, Method::POST, "/api/agents", json!({
        "name": "Picked", "role": "Architect",
        "runtime": { "runtime_kind": "cli_harness", "provider": "ClaudeCode", "model": "claude-haiku-5-5",
            "system_prompt": "", "main_prompt": "{{brief}}",
            "tools": { "read": false, "edit": false, "shell": false, "web": false, "library_item_ids": [] } },
        "output_contract": { "kind": "text", "expected_files": [] }, "budgets": { "timeout_secs": 30 }
    })).await?;
    let sonnet =
        json!({ "harness_id": "ClaudeCode", "model": "claude-sonnet-4-6", "effort": "high" });
    let codex = json!({ "harness_id": "Codex", "model": "gpt-5.4" });

    // (default CLI or null, request agent field, expected status, fake that runs, must hold in its args)
    let cases: [Case; 7] = [
        (
            Some(sonnet.clone()),
            None,
            200,
            "claude",
            "--model claude-sonnet-4-6 --effort high",
        ),
        (None, None, 200, "claude", "--resume conv-claude"),
        (
            Some(json!({ "harness_id": "Pi", "model": "pi-model", "effort": null })),
            None,
            200,
            "pi",
            "pi-model",
        ),
        // Back on Claude after Pi answered: the Pi conversation id is not resumed.
        (Some(sonnet), None, 200, "claude", "!--resume"),
        (Some(codex), None, 422, "", "not_installed"),
        // Picked in the panel (case 5): the agent wins over a default that cannot run.
        (None, None, 200, "claude", "claude-haiku-5-5"),
        (None, Some(Value::Null), 422, "", "not_installed"),
    ];
    for (i, (default_cli, agent_field, want, fake, check)) in cases.into_iter().enumerate() {
        if let Some(cli) = default_cli {
            let (st, body) = call(
                &d,
                Method::PATCH,
                "/api/settings",
                json!({ "default_cli": cli }),
            )
            .await?;
            assert_eq!(st, 200, "case {i}: {body}");
        }
        if i == 5 {
            let pick = json!({ "orchestrator_agent_id": agent["id"] });
            assert_eq!(call(&d, Method::PATCH, &chat_uri, pick).await?.0, 200);
        }
        let before = (runs(&logs, "claude").len(), runs(&logs, "pi").len());
        let (_, got) = call(&d, Method::GET, &chat_uri, Value::Null).await?;
        let stored = got["messages"].as_array().map_or(0, Vec::len);
        let mut body = json!({ "content": "Make a flow" });
        if let Some(a) = agent_field {
            body["orchestrator_agent_id"] = a;
        }
        let (st, resp) = call(&d, Method::POST, &msgs, body).await?;
        assert_eq!(st, want, "case {i}: {resp}");
        let after = (runs(&logs, "claude"), runs(&logs, "pi"));
        if want == 422 {
            let field = &resp["fields"][0];
            assert_eq!(
                (field["field"].as_str(), field["code"].as_str()),
                (Some("default_cli"), Some(check)),
                "case {i}"
            );
            assert!(
                resp["detail"].as_str().is_some_and(|m| m.contains("Codex")),
                "case {i}: {resp}"
            );
            assert_eq!(
                (after.0.len(), after.1.len()),
                before,
                "case {i}: nothing runs"
            );
            let (_, got) = call(&d, Method::GET, &chat_uri, Value::Null).await?;
            assert_eq!(
                got["messages"].as_array().map_or(0, Vec::len),
                stored,
                "case {i}: not stored"
            );
            assert!(
                got["chat"]["orchestrator_agent_id"].is_null() || i == 4,
                "case {i}: pick cleared"
            );
            continue;
        }
        let ran = if fake == "claude" { &after.0 } else { &after.1 };
        let args = ran.last().ok_or("no run")?;
        let was = if fake == "claude" { before.0 } else { before.1 };
        assert_eq!(ran.len(), was + 1, "case {i}");
        match check.strip_prefix('!') {
            Some(absent) => assert!(!args.contains(absent), "case {i}: {args}"),
            None => assert!(args.contains(check), "case {i}: {args}"),
        }
    }
    assert!(
        !logs.join("on-path.log").exists(),
        "the builder ran a CLI from PATH instead of the detected one"
    );
    Ok(())
}
