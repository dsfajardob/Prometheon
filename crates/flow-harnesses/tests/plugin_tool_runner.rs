//! Bounded host-to-plugin tool calls against the echo fixture plugin only (PLUGHOST-01).

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use flow_contracts::{
    PluginCallReason, PluginId, PluginServerEnv, PluginToolOutcome, PluginToolResult,
    PrometheonPluginManifest, WorkspacePaths,
};
use flow_harnesses::{
    PluginCallLimits, PluginServerSpec, is_os_baseline_env, is_process_alive,
    os_baseline_env_names, run_plugin_tool,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

type TestResult = Result<(), Box<dyn std::error::Error>>;
/// (server args, tool, arguments, timeout, cancel once the grandchild runs, expected outcome)
type BoundedCase = (
    &'static [&'static str],
    &'static str,
    Value,
    Duration,
    bool,
    PluginToolOutcome,
);

/// Set only in the child test process that carries a fake credential (no `set_var`).
const CHILD_MARK: &str = "PLUGHOST_ENV_CHILD";
const FAKE_SECRET: &str = "fake-uv-publish-token-value";

fn spec(
    workspace: &Path,
    extra_args: &[&str],
) -> Result<PluginServerSpec, Box<dyn std::error::Error>> {
    let root =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/echo-plugin");
    let manifest: PrometheonPluginManifest = serde_json::from_str(&std::fs::read_to_string(
        root.join("prometheon-plugin.json"),
    )?)?;
    let mut server = manifest.mcp_server.ok_or("fixture declares no server")?;
    server
        .args
        .extend(extra_args.iter().map(|a| (*a).to_owned()));
    // What the host's builder gives a call outside a run (as an action).
    let data = WorkspacePaths::of(workspace).plugin_data_dir(&manifest.plugin_id);
    let path = |p: &Path| p.to_string_lossy().into_owned();
    let set = [
        ("PROMETHEON_PLUGIN_ROOT", Some(path(&root))),
        ("PROMETHEON_WORKSPACE_ROOT", Some(path(workspace))),
        ("PROMETHEON_PLUGIN_DATA_DIR", data.as_deref().map(path)),
        ("PROMETHEON_PLUGIN_SETTINGS_JSON", Some("{}".to_owned())),
    ];
    let env = PluginServerEnv {
        set: (set.into_iter())
            .filter_map(|(k, v)| Some((k.to_owned(), v?)))
            .collect(),
        unset: Vec::new(),
        passed_names: (os_baseline_env_names().map(str::to_owned))
            .chain(manifest.env_names)
            .collect(),
    };
    Ok(PluginServerSpec {
        plugin_id: PluginId::new(manifest.plugin_id),
        server,
        plugin_root: root,
        env,
    })
}

fn limits(timeout: Duration) -> PluginCallLimits {
    PluginCallLimits {
        timeout,
        cancel: CancellationToken::new(),
    }
}

async fn call(
    spec: &PluginServerSpec,
    tool: &str,
    args: Value,
    limits: &PluginCallLimits,
) -> PluginToolResult {
    run_plugin_tool(spec, tool, args, PluginCallReason::Action, limits).await
}

fn text_of(outcome: &PluginToolOutcome) -> Option<(Value, bool)> {
    let PluginToolOutcome::Ok { content, is_error } = outcome else {
        return None;
    };
    let text = content.get(0)?.get("text")?.as_str()?;
    Some((serde_json::from_str(text).ok()?, *is_error))
}

/// A process the tree owned is gone once the call returned (it may need a moment to be reaped).
async fn assert_gone(pid: u32) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while is_process_alive(pid) && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!is_process_alive(pid), "grandchild {pid} survived the call");
}

/// Polls (10 s at most) until the fixture wrote its grandchild's pid.
async fn wait_for_pid(file: &Path) -> Result<u32, Box<dyn std::error::Error>> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(pid) = std::fs::read_to_string(file)
            .ok()
            .and_then(|t| t.trim().parse().ok())
        {
            return Ok(pid);
        }
        if Instant::now() > deadline {
            return Err("the fixture never wrote its grandchild's pid".into());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn answered_calls_in_both_framings_with_only_allowed_env() -> TestResult {
    if std::env::var_os(CHILD_MARK).is_none() {
        // Rerun this test in a child process whose environment holds a fake uv credential.
        let mut child = tokio::process::Command::new(std::env::current_exe()?);
        child
            .args([
                "answered_calls_in_both_framings_with_only_allowed_env",
                "--exact",
            ])
            .env(CHILD_MARK, "1")
            .env("UV_PUBLISH_TOKEN", FAKE_SECRET)
            .env("CARGO_PKG_NAME", "flow-harnesses")
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        let out = tokio::time::timeout(Duration::from_secs(120), child.output()).await??;
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
        return Ok(());
    }
    // What the OS itself adds to an empty environment (`__CF_USER_TEXT_ENCODING` on macOS).
    let probe = std::process::Command::new("node")
        .args([
            "-e",
            "process.stdout.write(JSON.stringify(Object.keys(process.env)))",
        ])
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .stdin(std::process::Stdio::null())
        .output()?;
    let os_added: Vec<String> = serde_json::from_slice(&probe.stdout)?;
    let ws = tempfile::tempdir()?;
    for framing in [&[][..], &["--framed"][..]] {
        let spec = spec(ws.path(), framing)?;
        let limits = limits(Duration::from_secs(20));
        let echo = call(&spec, "echo", json!({ "say": "hi" }), &limits).await;
        let (body, is_error) = text_of(&echo.outcome).ok_or("echo did not answer")?;
        assert!(!is_error);
        assert_eq!(body["arguments"], json!({ "say": "hi" }));
        let names: Vec<&str> = body["env_names"]
            .as_array()
            .ok_or("no names")?
            .iter()
            .filter_map(Value::as_str)
            .collect();
        for runtime in [
            "PATH",
            "PROMETHEON_PLUGIN_ROOT",
            "PROMETHEON_WORKSPACE_ROOT",
            "PROMETHEON_PLUGIN_DATA_DIR",
            "PROMETHEON_PLUGIN_SETTINGS_JSON",
        ] {
            assert!(names.contains(&runtime), "{runtime} missing");
        }
        assert!(
            names.contains(&"CARGO_PKG_NAME"),
            "a declared variable is missing"
        );
        for name in &names {
            let allowed = is_os_baseline_env(name)
                || os_added.iter().any(|added| added == name)
                || name.starts_with("PROMETHEON_")
                || spec.env.passed_names.iter().any(|d| d == name);
            assert!(allowed, "{name} reached the plugin without being declared");
        }
        assert!(!serde_json::to_string(&echo)?.contains(FAKE_SECRET));

        let pinged = call(&spec, "ping_first", json!({}), &limits).await;
        assert_eq!(
            text_of(&pinged.outcome),
            Some((json!({ "pinged": true }), false))
        );
        let empty = call(&spec, "empty_reply", json!({}), &limits).await;
        assert!(matches!(empty.outcome, PluginToolOutcome::Failed { .. }));
        let failed = call(&spec, "fail", json!({}), &limits).await;
        assert_eq!(text_of(&failed.outcome).map(|(_, e)| e), Some(true));
        let unknown = call(&spec, "missing", json!({}), &limits).await;
        assert!(matches!(unknown.outcome, PluginToolOutcome::Failed { .. }));

        let spawned = call(&spec, "grandchild", json!({}), &limits).await;
        let (body, _) = text_of(&spawned.outcome).ok_or("grandchild did not answer")?;
        assert_gone(u32::try_from(body["pid"].as_u64().ok_or("no pid")?)?).await;
    }
    Ok(())
}

#[tokio::test]
async fn bounded_calls_end_the_whole_tree() -> TestResult {
    let ws = tempfile::tempdir()?;
    let pid_file = ws.path().join("grandchild.pid");
    let hang = json!({ "pid_file": pid_file });
    let second = Duration::from_secs(1);
    let cases: [BoundedCase; 4] = [
        // Three seconds: the pid is written long before the timeout, and is required below.
        (
            &[],
            "hang",
            hang.clone(),
            Duration::from_secs(3),
            false,
            PluginToolOutcome::TimedOut,
        ),
        (
            &[],
            "hang",
            hang,
            Duration::from_secs(30),
            true,
            PluginToolOutcome::Cancelled,
        ),
        (
            &[],
            "flood",
            json!({}),
            Duration::from_secs(20),
            false,
            PluginToolOutcome::OutputTooLarge,
        ),
        (
            &["--stderr-only"],
            "echo",
            json!({}),
            second,
            false,
            PluginToolOutcome::TimedOut,
        ),
    ];
    for (args, tool, arguments, timeout, cancel, expected) in cases {
        let _ = std::fs::remove_file(&pid_file);
        let (spec, limits) = (spec(ws.path(), args)?, limits(timeout));
        let token = limits.cancel.clone();
        let started = Instant::now();
        let task = tokio::spawn(async move { call(&spec, tool, arguments, &limits).await });
        let grandchild = if tool == "hang" {
            Some(wait_for_pid(&pid_file).await?)
        } else {
            None
        };
        if cancel {
            token.cancel();
        }
        let result = task.await?;
        assert_eq!(result.outcome, expected, "{tool} {args:?}");
        assert!(started.elapsed() < timeout.min(Duration::from_secs(5)) + Duration::from_secs(3));
        if let Some(pid) = grandchild {
            assert_gone(pid).await;
        }
    }
    Ok(())
}
