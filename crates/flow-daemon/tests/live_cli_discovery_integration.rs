//! End-to-end integration tests for live CLI model discovery and live plan quota probing.
//! Uses deterministic fake POSIX shell shims only — never invokes real CLIs.
#![cfg(unix)]
#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::{os::unix::fs::PermissionsExt, path::Path, sync::Arc, time::Duration};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{AgentProfile, HarnessOverview, PlansOverviewResponse};
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon_with_detector};
use flow_harnesses::HostCliProviderDetector;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

async fn start_with_fake_bins(data_dir: &Path, bin_dir: &Path) -> TestResult<RunningDaemon> {
    let detector = Arc::new(HostCliProviderDetector::with_options(
        Some(vec![bin_dir.to_path_buf()]),
        Duration::from_millis(2_500),
    ));
    let config = DaemonConfig {
        data_dir: data_dir.to_path_buf(),
        host: "127.0.0.1".to_owned(),
        port: 0,
        static_dir: None,
        allowed_origins: Vec::new(),
        git_config_global: support::test_git_config(),
        plugin_clone_dir: std::env::temp_dir(),
    };
    Ok(start_daemon_with_detector(support::accepted(config), detector).await?)
}

async fn send(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, Value)> {
    let builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin())
        .header(header::CONTENT_TYPE, "application/json");
    let request = match body {
        Some(payload) => builder.body(Body::from(serde_json::to_vec(&payload)?))?,
        None => builder.body(Body::empty())?,
    };
    let response = daemon.router().oneshot(request).await?;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 16 * 1024 * 1024).await?;
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)?
    };
    Ok((status, value))
}

fn write_executable(path: &Path, script: &str) -> TestResult {
    std::fs::write(path, script)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

fn write_claude_shim(bin_dir: &Path, log: &Path, model_id: &str, five_hour_pct: f64) -> TestResult {
    let log_str = log.display();
    let script = format!(
        r#"#!/bin/sh
printf 'claude %s\n' "$*" >> '{log_str}'
case "$1" in
  --version) echo '2.1.352 (Claude Code)' ;;
  auth) echo '{{"loggedIn":true}}' ;;
  --print)
    while IFS= read -r line; do
      case "$line" in
        *initialize*)
          printf '%s\n' '{{"type":"control_response","response":{{"subtype":"success","request_id":"prometheon-models","response":{{"models":[{{"value":"default","resolvedModel":"{model_id}","displayName":"Default (recommended)","supportedEffortLevels":["low","medium","high","xhigh","max"]}},{{"value":"opus","resolvedModel":"{model_id}","displayName":"Claude Live Opus","supportedEffortLevels":["low","medium","high","xhigh","max"]}},{{"value":"sonnet","resolvedModel":"claude-sonnet-5-5","displayName":"Claude Sonnet 5.5","supportedEffortLevels":["low","medium","high"]}}]}}}}}}'
          ;;
        *get_usage*)
          printf '%s\n' '{{"type":"control_response","response":{{"subtype":"success","request_id":"prometheon-usage","response":{{"rate_limits":{{"five_hour":{{"utilization":{five_hour_pct},"resets_at":"2026-12-31T01:00:00+00:00"}},"seven_day":{{"utilization":18.0,"resets_at":"2027-01-05T00:00:00+00:00"}}}}}}}}}}'
          ;;
      esac
    done
    ;;
esac
"#
    );
    write_executable(&bin_dir.join("claude"), &script)
}

fn write_codex_shim(bin_dir: &Path, log: &Path, primary_pct: u32) -> TestResult {
    let log_str = log.display();
    let script = format!(
        r#"#!/bin/sh
printf 'codex %s\n' "$*" >> '{log_str}'
case "$1" in
  --version) echo 'codex-cli 0.180.0' ;;
  login) echo 'Logged in' ;;
  app-server)
    while IFS= read -r line; do
      case "$line" in
        *'"method":"initialize"'*)
          printf '%s\n' '{{"id":1,"result":{{"userAgent":"codex-fake/0.180.0"}}}}'
          ;;
        *'"method":"model/list"'*)
          printf '%s\n' '{{"id":2,"result":{{"data":[{{"id":"gpt-6.3-astra","model":"gpt-6.3-astra","displayName":"GPT-6.3 Astra","hidden":false,"isDefault":true,"defaultReasoningEffort":"high","supportedReasoningEfforts":[{{"reasoningEffort":"low"}},{{"reasoningEffort":"high"}},{{"reasoningEffort":"xhigh"}}],"inputModalities":["text","image"]}},{{"id":"gpt-6.2-sol","model":"gpt-6.2-sol","displayName":"GPT-6.2 Sol","hidden":false,"isDefault":false,"supportedReasoningEfforts":[{{"reasoningEffort":"low"}},{{"reasoningEffort":"medium"}}],"inputModalities":["text"]}}]}}}}'
          ;;
        *'"method":"account/rateLimits/read"'*)
          printf '%s\n' '{{"id":2,"result":{{"rateLimits":{{"primary":{{"usedPercent":{primary_pct},"windowDurationMins":300,"resetsAt":1800000000}},"secondary":{{"usedPercent":12,"windowDurationMins":10080,"resetsAt":1800500000}}}}}}}}'
          ;;
      esac
    done
    ;;
esac
"#
    );
    write_executable(&bin_dir.join("codex"), &script)
}

fn write_agy_shim(bin_dir: &Path, log: &Path) -> TestResult {
    let log_str = log.display();
    let script = format!(
        r#"#!/bin/sh
printf 'agy %s\n' "$*" >> '{log_str}'
case "$1" in
  --version) echo 'agy 1.6.6' ;;
  models)
    echo '⠋ Fetching models...' >&2
    printf 'gemini-4-neon-high\tGemini Neon (High)\ngemini-4-carbon-high\tGemini Carbon (High)\n'
    ;;
  usage)
    printf '%s\n' '{{"status":"SUCCESS","command":{{"name":"usage","data":{{"groups":[{{"name":"Gemini Models","buckets":[{{"id":"gemini-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":0.80,"reset_time":"2026-12-31T01:00:00Z"}},{{"id":"gemini-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.65,"reset_time":"2027-01-05T00:00:00Z"}}]}}]}}}}}}'
    ;;
esac
"#
    );
    write_executable(&bin_dir.join("agy"), &script)
}

fn write_opencode_shim(bin_dir: &Path, log: &Path) -> TestResult {
    let log_str = log.display();
    let script = format!(
        r#"#!/bin/sh
printf 'opencode %s\n' "$*" >> '{log_str}'
case "$1" in
  --version) echo '2.6.7' ;;
  auth) echo '[]' ;;
  models)
    printf 'opencode/big-pickle\nopencode/flint-v1.1-free\n'
    ;;
esac
"#
    );
    write_executable(&bin_dir.join("opencode"), &script)
}

#[tokio::test]
async fn live_cli_models_and_quotas_populate_at_boot_stay_readonly_on_get_and_refresh_on_post()
-> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let bin_dir = tmp.path().join("bin");
    let spawns_log = tmp.path().join("spawns.log");
    std::fs::create_dir_all(&bin_dir)?;

    write_claude_shim(&bin_dir, &spawns_log, "claude-opus-5-5", 42.5)?;
    write_codex_shim(&bin_dir, &spawns_log, 31)?;
    write_agy_shim(&bin_dir, &spawns_log)?;
    write_opencode_shim(&bin_dir, &spawns_log)?;

    let daemon = start_with_fake_bins(&data_dir, &bin_dir).await?;

    // Wait for boot warm-up to finish via GET /api/harnesses (which awaits the initial cache).
    let (status, raw_harnesses) = send(&daemon, Method::GET, "/api/harnesses", None).await?;
    assert_eq!(status, StatusCode::OK, "{raw_harnesses}");
    let overviews: Vec<HarnessOverview> = serde_json::from_value(raw_harnesses)?;

    let find = |id: &str| {
        overviews
            .iter()
            .find(|h| h.descriptor.harness_id.as_str() == id)
            .cloned()
    };

    let claude = find("ClaudeCode").ok_or("missing ClaudeCode")?;
    assert!(claude.detection.installed);
    assert_eq!(
        claude.descriptor.default_model.as_deref(),
        Some("claude-opus-5-5")
    );
    let claude_ids: Vec<&str> = claude
        .descriptor
        .models
        .iter()
        .map(|m| m.id.as_str())
        .collect();
    assert_eq!(claude_ids, vec!["claude-opus-5-5", "claude-sonnet-5-5"]);

    let codex = find("Codex").ok_or("missing Codex")?;
    assert_eq!(
        codex.descriptor.default_model.as_deref(),
        Some("gpt-6.3-astra")
    );
    let codex_ids: Vec<&str> = codex
        .descriptor
        .models
        .iter()
        .map(|m| m.id.as_str())
        .collect();
    assert_eq!(codex_ids, vec!["gpt-6.3-astra", "gpt-6.2-sol"]);
    assert_eq!(codex.descriptor.models[0].supports_vision, Some(true));
    assert_eq!(codex.descriptor.models[1].supports_vision, Some(false));

    let agy = find("Antigravity").ok_or("missing Antigravity")?;
    // `agy models` does not mark a default model; descriptor leaves default_model honest (None).
    assert_eq!(agy.descriptor.default_model, None);
    let agy_ids: Vec<&str> = agy
        .descriptor
        .models
        .iter()
        .map(|m| m.id.as_str())
        .collect();
    assert_eq!(agy_ids, vec!["gemini-4-neon-high", "gemini-4-carbon-high"]);

    let oc = find("OpenCode").ok_or("missing OpenCode")?;
    let oc_ids: Vec<&str> = oc.descriptor.models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(
        oc_ids,
        vec!["opencode/big-pickle", "opencode/flint-v1.1-free"]
    );

    // Strict GET Rule: truncate spawns log and confirm GET endpoints spawn ZERO subprocesses.
    std::fs::write(&spawns_log, "")?;
    let (status, _) = send(&daemon, Method::GET, "/api/harnesses", None).await?;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = send(&daemon, Method::GET, "/api/catalog", None).await?;
    assert_eq!(status, StatusCode::OK);
    let (status, raw_plans) = send(&daemon, Method::GET, "/api/plans", None).await?;
    assert_eq!(status, StatusCode::OK, "{raw_plans}");
    assert_eq!(
        std::fs::read_to_string(&spawns_log)?,
        "",
        "GET routes must never spawn CLI subprocesses"
    );

    // Boot warm-up already populated live quota windows for Claude, Antigravity, and Codex.
    let plans: PlansOverviewResponse = serde_json::from_value(raw_plans)?;
    let window_pct = |plans: &PlansOverviewResponse, harness: &str, key: &str| {
        plans
            .windows
            .iter()
            .find(|w| w.harness_id.as_str() == harness && w.sample.window_key == key)
            .and_then(|w| w.sample.used_percent)
    };
    assert_eq!(window_pct(&plans, "ClaudeCode", "five_hour"), Some(42.5));
    assert_eq!(window_pct(&plans, "ClaudeCode", "seven_day"), Some(18.0));
    assert_eq!(window_pct(&plans, "Antigravity", "gemini-5h"), Some(20.0));
    assert_eq!(
        window_pct(&plans, "Antigravity", "gemini-weekly"),
        Some(35.0)
    );
    assert_eq!(window_pct(&plans, "Codex", "5h"), Some(31.0));
    assert_eq!(window_pct(&plans, "Codex", "weekly"), Some(12.0));

    // Mutate fake Claude CLI (new model + new usage); cached GET stays unchanged until POST refresh.
    write_claude_shim(&bin_dir, &spawns_log, "claude-opus-6-0", 77.0)?;
    let (status, refreshed_harnesses) =
        send(&daemon, Method::POST, "/api/harnesses/refresh", None).await?;
    assert_eq!(status, StatusCode::OK, "{refreshed_harnesses}");
    let refreshed: Vec<HarnessOverview> = serde_json::from_value(refreshed_harnesses)?;
    let claude_after = refreshed
        .iter()
        .find(|h| h.descriptor.harness_id.as_str() == "ClaudeCode")
        .ok_or("missing ClaudeCode after refresh")?;
    assert_eq!(
        claude_after.descriptor.default_model.as_deref(),
        Some("claude-opus-6-0")
    );
    assert!(
        claude_after
            .descriptor
            .models
            .iter()
            .any(|m| m.id == "claude-opus-6-0")
    );

    // Mutate fake Codex quota and refresh via POST /api/plans/refresh.
    write_codex_shim(&bin_dir, &spawns_log, 84)?;
    let (status, refreshed_plans_raw) =
        send(&daemon, Method::POST, "/api/plans/refresh", None).await?;
    assert_eq!(status, StatusCode::OK, "{refreshed_plans_raw}");
    let refreshed_plans: PlansOverviewResponse = serde_json::from_value(refreshed_plans_raw)?;
    assert_eq!(
        window_pct(&refreshed_plans, "ClaudeCode", "five_hour"),
        Some(77.0)
    );
    assert_eq!(window_pct(&refreshed_plans, "Codex", "5h"), Some(84.0));

    // Subsequent GET /api/plans returns the refreshed values with zero subprocesses.
    std::fs::write(&spawns_log, "")?;
    let (status, cached_plans_raw) = send(&daemon, Method::GET, "/api/plans", None).await?;
    assert_eq!(status, StatusCode::OK);
    let cached_plans: PlansOverviewResponse = serde_json::from_value(cached_plans_raw)?;
    assert_eq!(window_pct(&cached_plans, "Codex", "5h"), Some(84.0));
    assert_eq!(std::fs::read_to_string(&spawns_log)?, "");

    // User price overrides work on live-discovered models.
    let (status, saved_price) = send(
        &daemon,
        Method::PUT,
        "/api/harnesses/ClaudeCode/models/claude-opus-6-0/price",
        Some(json!({ "input": 6.0, "output": 30.0 })),
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{saved_price}");
    assert_eq!(saved_price["source"], "user");

    // Creating an agent with empty model ("CLI default") succeeds.
    let (status, created) = send(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(json!({
            "project_id": null,
            "name": "CLI Default Agent",
            "role": "Engineer",
            "runtime": {
                "runtime_kind": "cli_harness",
                "provider": "ClaudeCode",
                "model": "",
                "system_prompt": "Work cleanly.",
                "main_prompt": "{{brief}}",
                "tools": { "read": true, "edit": true, "shell": false, "web": false, "library_item_ids": [] }
            },
            "output_contract": { "kind": "any" },
            "budgets": { "timeout_secs": 120 }
        })),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let created_agent: AgentProfile = serde_json::from_value(created)?;
    assert!(created_agent.id.as_str().starts_with("agt_"));

    daemon.shutdown().await;
    Ok(())
}
