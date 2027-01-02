// The fake CLIs are POSIX shell scripts.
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
use flow_contracts::{
    AgentProfile, AttentionKind, AttentionSnapshot, HarnessId, HarnessOverview, LoginState,
    catalog::{CatalogRefreshDiff, ModelCatalogOverridesFile},
};
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon_with_detector};
use flow_harnesses::HostCliProviderDetector;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

async fn start(data_dir: &Path, bin_dir: &Path) -> TestResult<RunningDaemon> {
    let detector = Arc::new(HostCliProviderDetector::with_options(
        Some(vec![bin_dir.to_path_buf()]),
        Duration::from_millis(1_500),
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

/// A fake CLI answering `--version` and the shell `case` arm given.
fn write_shim(bin_dir: &Path, name: &str, case: &str) -> TestResult {
    let path = bin_dir.join(name);
    let script = format!(
        "#!/bin/sh\ncase \"$1\" in\n--version) echo '{name} 1.0.0-fake' ;;\n{case}\nesac\n"
    );
    std::fs::write(&path, script)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

/// Fake CLIs answering `--version` and their sign-in probe; the account details they print must
/// never reach the API.
#[tokio::test]
async fn login_probes_report_signed_in_state_only() -> TestResult {
    let tmp = TempDir::new()?;
    let bin_dir = tmp.path().join("bin");
    std::fs::create_dir_all(&bin_dir)?;
    let shims = [
        (
            "claude",
            r#"auth) echo '{"loggedIn":true,"email":"someone@example.test"}' ;;"#,
        ),
        ("codex", "login) echo 'Not logged in' >&2; exit 1 ;;"),
        (
            "opencode",
            r#"auth) echo '[{"id":"p","name":"P","connections":[{"type":"oauth","id":"c","label":"someone@example.test","method":"m"}]}]' ;;"#,
        ),
        ("agy", "*) echo '{\"loggedIn\":true}' ;;"),
    ];
    for (name, case) in shims {
        write_shim(&bin_dir, name, case)?;
    }

    let daemon = start(&tmp.path().join("data"), &bin_dir).await?;
    let (status, raw) = send(&daemon, Method::GET, "/api/harnesses", None).await?;
    assert_eq!(status, StatusCode::OK);
    assert!(!raw.to_string().contains("someone@example.test"));
    let overviews: Vec<HarnessOverview> = serde_json::from_value(raw)?;
    for (harness, expected) in [
        ("ClaudeCode", LoginState::SignedIn),
        ("Codex", LoginState::SignedOut),
        ("OpenCode", LoginState::SignedIn),
        ("Antigravity", LoginState::Unknown),
    ] {
        let overview = overviews
            .iter()
            .find(|item| item.descriptor.harness_id.as_str() == harness)
            .ok_or(format!("missing {harness}"))?;
        assert!(overview.detection.installed, "{harness} installed");
        assert_eq!(overview.detection.login, expected, "{harness}");
    }
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn catalog_overrides_persist_refresh_is_a_dry_run_and_removed_models_need_you() -> TestResult
{
    let tmp = TempDir::new()?;
    let (data_dir, bin_dir) = (tmp.path().join("data"), tmp.path().join("bin"));
    std::fs::create_dir_all(&bin_dir)?;
    // Fake `claude` CLI serving live models via the stream-json `initialize` control handshake.
    write_shim(
        &bin_dir,
        "claude",
        concat!(
            "--print) IFS= read -r _line || true; ",
            r#"printf '%s\n' '{"type":"control_response","response":{"subtype":"success","request_id":"prometheon-models","response":{"models":[{"value":"default","resolvedModel":"claude-opus-4-6","displayName":"Claude Opus 4.6","supportedEffortLevels":["low","medium","high","max"]},{"value":"sonnet","resolvedModel":"claude-sonnet-4-6","displayName":"Claude Sonnet 4.6","supportedEffortLevels":["low","medium","high"]},{"value":"haiku","resolvedModel":"claude-haiku-5-5","displayName":"Claude Haiku 5.5","supportedEffortLevels":["low","medium","high"]}]}}}' ;;"#,
            "\n*) exit 1 ;;"
        ),
    )?;
    let daemon = start(&data_dir, &bin_dir).await?;

    let (status, empty) = send(&daemon, Method::GET, "/api/catalog", None).await?;
    assert_eq!(status, StatusCode::OK);
    let empty: ModelCatalogOverridesFile = serde_json::from_value(empty)?;
    assert!(empty.harnesses.is_empty());
    assert!(!data_dir.join("catalog.json").exists());

    let model = |id: &str| json!({ "id": id, "label": id, "efforts": [] });
    let entry = |extra: Value| {
        let mut base = json!({ "harness_id": "ClaudeCode" });
        if let (Some(base), Some(extra)) = (base.as_object_mut(), extra.as_object()) {
            base.extend(extra.clone());
        }
        json!({ "schema_version": 1, "harnesses": { "ClaudeCode": base } })
    };
    let secret = json!({ "id": "m", "label": "sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789", "efforts": [] });
    for (label, body) in [
        ("secret", entry(json!({ "user_overrides": [secret] }))),
        ("schema", json!({ "schema_version": 99, "harnesses": {} })),
        (
            "harness",
            json!({ "schema_version": 1, "harnesses": { "Nope": { "harness_id": "Nope" } } }),
        ),
        (
            "model id",
            entry(json!({ "user_overrides": [model("-rf")] })),
        ),
        (
            "login_status",
            entry(json!({ "login_status": "logged_in" })),
        ),
        ("cli_version", entry(json!({ "cli_version": "1.0.0" }))),
    ] {
        let (status, error) = send(&daemon, Method::PUT, "/api/catalog", Some(body)).await?;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{label}");
        if label.contains('_') {
            assert!(error.to_string().contains(label), "{error}");
        }
    }

    let saved = entry(json!({
        "user_overrides": [model("my-local-model")],
        "removed_model_ids": ["claude-sonnet-4-6"],
        "refreshed_at_utc_ms": 5
    }));
    let (status, _) = send(&daemon, Method::PUT, "/api/catalog", Some(saved)).await?;
    assert_eq!(status, StatusCode::OK);
    let on_disk = std::fs::read(data_dir.join("catalog.json"))?;
    let (_, read_back) = send(&daemon, Method::GET, "/api/catalog", None).await?;
    let read_back: ModelCatalogOverridesFile = serde_json::from_value(read_back)?;
    let claude = read_back
        .harnesses
        .values()
        .next()
        .ok_or("missing ClaudeCode entry")?;
    assert_eq!(claude.user_overrides[0].id, "my-local-model");
    let merged = read_back.merged.ok_or("missing merged catalogs")?;
    let claude_merged = merged
        .get(&HarnessId::new("ClaudeCode"))
        .ok_or("missing merged ClaudeCode")?;
    let sonnet = claude_merged
        .entries
        .iter()
        .find(|e| e.model.id == "claude-sonnet-4-6")
        .ok_or("missing sonnet entry")?;
    assert_eq!(sonnet.removed, Some(true));
    assert!(
        claude_merged
            .suggestions
            .contains(&"my-local-model".to_owned())
    );
    assert!(
        !claude_merged
            .suggestions
            .contains(&"claude-sonnet-4-6".to_owned())
    );
    assert!(!String::from_utf8(std::fs::read(data_dir.join("catalog.json"))?)?.contains("merged"));

    let file = entry(json!({ "cli_models": [model("claude-opus-4-6"), model("brand-new")] }));
    let (status, diffs) = send(&daemon, Method::POST, "/api/catalog/refresh", Some(file)).await?;
    assert_eq!(status, StatusCode::OK);
    let diffs: Vec<CatalogRefreshDiff> = serde_json::from_value(diffs)?;
    let diff = diffs.first().ok_or("missing diff")?;
    let ids = |items: &[flow_contracts::catalog::CatalogDiffModelEntry]| {
        items.iter().map(|i| i.model.id.clone()).collect::<Vec<_>>()
    };
    assert_eq!(ids(&diff.added), ["brand-new"]);
    assert!(ids(&diff.removed).contains(&"claude-haiku-5-5".to_owned()));
    assert!(!ids(&diff.removed).contains(&"my-local-model".to_owned()));
    assert_eq!(std::fs::read(data_dir.join("catalog.json"))?, on_disk);

    let (status, agent) = send(&daemon, Method::POST, "/api/agents", Some(json!({
        "project_id": null, "name": "Stale Model", "role": "Dev",
        "runtime": { "runtime_kind": "cli_harness", "provider": "ClaudeCode", "model": "claude-sonnet-4-6", "system_prompt": "t", "main_prompt": "{{brief}}", "tools": { "read": true, "edit": false, "shell": false, "web": false, "library_item_ids": [] } },
        "output_contract": { "kind": "any" }, "budgets": { "timeout_secs": 30 }
    }))).await?;
    assert!(status.is_success(), "{agent}");
    let agent: AgentProfile = serde_json::from_value(agent)?;
    let (status, items) = send(&daemon, Method::GET, "/api/attention", None).await?;
    assert_eq!(status, StatusCode::OK);
    let items = serde_json::from_value::<AttentionSnapshot>(items)?.items;
    let item = items
        .iter()
        .find(|item| item.id == format!("att_model_removed_{}", agent.id))
        .ok_or("missing removed-model attention item")?;
    assert_eq!(item.kind, AttentionKind::ModelRemoved);
    assert!(item.sentence.contains("claude-sonnet-4-6"));
    // The CLI is named as people read it, and the row waits since the catalog's refresh.
    let claude = (daemon.state().harness_registry).descriptor(&HarnessId::new("ClaudeCode"));
    let name = claude.ok_or("no ClaudeCode descriptor")?.display_name;
    let named = format!("which {name} no longer lists");
    assert!(item.sentence.contains(&named), "{}", item.sentence);
    assert_eq!(item.waiting_since_utc_ms, 5);

    // A hand-broken catalog.json skips only the removed-model items.
    std::fs::write(data_dir.join("catalog.json"), "{ not json")?;
    let (status, items) = send(&daemon, Method::GET, "/api/attention", None).await?;
    assert_eq!(status, StatusCode::OK, "{items}");
    let items = serde_json::from_value::<AttentionSnapshot>(items)?.items;
    assert!(items.iter().all(|i| i.kind != AttentionKind::ModelRemoved));
    daemon.shutdown().await;
    Ok(())
}
