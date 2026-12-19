//! Bounded host-to-plugin tool calls against the echo fixture plugin only (PLUGHOST-01).

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use flow_contracts::{
    PluginCallReason, PluginId, PluginToolOutcome, PluginToolResult, PrometheonPluginManifest,
};
use flow_harnesses::{PluginCallLimits, PluginServerSpec, is_process_alive, run_plugin_tool};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

type TestResult = Result<(), Box<dyn std::error::Error>>;
/// (server args, tool, arguments, timeout, cancel after, expected outcome)
type BoundedCase = (
    &'static [&'static str],
    &'static str,
    Value,
    Duration,
    Option<Duration>,
    PluginToolOutcome,
);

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
    Ok(PluginServerSpec {
        plugin_id: PluginId::new(manifest.plugin_id),
        server,
        plugin_root: root,
        workspace_root: workspace.to_path_buf(),
        settings_json: "{}".into(),
        run_id: None,
        env_names: manifest.env_names,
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

#[tokio::test]
async fn answered_calls_in_both_framings_with_only_allowed_env() -> TestResult {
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
        assert_eq!(
            names.contains(&"CARGO_PKG_NAME"),
            std::env::var_os("CARGO_PKG_NAME").is_some()
        );
        assert!(
            !names.contains(&"CARGO_MANIFEST_DIR"),
            "an undeclared variable reached the plugin"
        );
        assert!(!serde_json::to_string(&echo)?.contains(env!("CARGO_MANIFEST_DIR")));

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
        (
            &[],
            "hang",
            hang.clone(),
            second,
            None,
            PluginToolOutcome::TimedOut,
        ),
        (
            &[],
            "hang",
            hang,
            Duration::from_secs(30),
            Some(Duration::from_millis(500)),
            PluginToolOutcome::Cancelled,
        ),
        (
            &[],
            "flood",
            json!({}),
            Duration::from_secs(20),
            None,
            PluginToolOutcome::OutputTooLarge,
        ),
        (
            &["--stderr-only"],
            "echo",
            json!({}),
            second,
            None,
            PluginToolOutcome::TimedOut,
        ),
    ];
    for (args, tool, arguments, timeout, cancel_after, expected) in cases {
        let _ = std::fs::remove_file(&pid_file);
        let limits = limits(timeout);
        if let Some(after) = cancel_after {
            let token = limits.cancel.clone();
            tokio::spawn(async move {
                tokio::time::sleep(after).await;
                token.cancel();
            });
        }
        let started = Instant::now();
        let result = call(&spec(ws.path(), args)?, tool, arguments, &limits).await;
        assert_eq!(result.outcome, expected, "{tool} {args:?}");
        assert!(started.elapsed() < timeout.min(Duration::from_secs(5)) + Duration::from_secs(3));
        if let Ok(pid) = std::fs::read_to_string(&pid_file) {
            assert_gone(pid.trim().parse()?).await;
        }
    }
    Ok(())
}
