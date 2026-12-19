#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    process::Command,
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{CliProviderDetector, HarnessDetection};
use flow_contracts::{PluginListEntry, PluginPin, PluginPreview, PluginState, PluginsListResponse};
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon_with_detector};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// No CLI is probed: the tests never start a real CLI.
struct NoClis;
#[async_trait]
impl CliProviderDetector for NoClis {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![]
    }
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

/// Copies the fixture plugin into `dest` with `edit` applied to its manifest.
fn fixture_copy(dest: &Path, edit: impl Fn(&mut Value)) -> TestResult<PathBuf> {
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/plugins/fixture-notes");
    std::fs::create_dir_all(dest)?;
    let mut manifest: Value = serde_json::from_str(&std::fs::read_to_string(
        src.join("prometheon-plugin.json"),
    )?)?;
    edit(&mut manifest);
    std::fs::write(dest.join("prometheon-plugin.json"), manifest.to_string())?;
    std::fs::copy(src.join("server.mjs"), dest.join("server.mjs"))?;
    Ok(dest.to_path_buf())
}

fn git(dir: &Path, args: &[&str]) -> TestResult<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@t.local",
            "-c",
            "commit.gpgsign=false",
        ])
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

#[tokio::test]
async fn plugins_list_preview_and_install_write_only_the_registry() -> TestResult {
    let (data, tmp) = (TempDir::new()?, TempDir::new()?);
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(config, std::sync::Arc::new(NoClis)).await?;
    let before = files_under(data.path());

    // AC1/AC2: bundled plugins are available, not installed; env shows set or not, never values.
    let (status, list) = call(&d, Method::GET, "/api/plugins", None).await?;
    let list: PluginsListResponse = serde_json::from_value(list)?;
    assert_eq!(status, StatusCode::OK);
    assert!(list.installed.is_empty() && !list.available.is_empty());
    assert!(list.available.iter().all(|e| e.record.is_none()));
    assert_eq!(files_under(data.path()), before, "a GET writes nothing");

    // AC3/AC4 on a local folder: preview, then install against the previewed hash only.
    let local = fixture_copy(&tmp.path().join("local"), |_| {})?;
    let source = json!({ "kind": "local_folder", "path": local });
    let (status, preview) = call(
        &d,
        Method::POST,
        "/api/plugins/preview",
        Some(source.clone()),
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let preview: PluginPreview = serde_json::from_value(preview)?;
    assert_eq!(
        preview.trust_review.reads_env,
        ["PATH", "PROMETHEON_FIXTURE_UNSET_VAR"]
    );
    let install = |hash: &str| json!({ "source": source, "approved_review_hash": hash });
    let (status, body) = call(
        &d,
        Method::POST,
        "/api/plugins/install",
        Some(install("stale")),
    )
    .await?;
    assert_eq!(
        (status, refusal(&body)),
        (StatusCode::CONFLICT, "review_changed")
    );
    let hash = preview.review_hash.to_string();
    let (status, body) = call(
        &d,
        Method::POST,
        "/api/plugins/install",
        Some(install(&hash)),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let entry: PluginListEntry = serde_json::from_value(body)?;
    assert_eq!(entry.state, PluginState::Off);
    assert!(matches!(
        entry.record.map(|r| r.pin),
        Some(PluginPin::ContentHash { .. })
    ));
    let (status, body) = call(
        &d,
        Method::POST,
        "/api/plugins/install",
        Some(install(&hash)),
    )
    .await?;
    assert_eq!(
        (status, refusal(&body)),
        (StatusCode::UNPROCESSABLE_ENTITY, "duplicate_plugin")
    );

    // Ruling 1: an unknown capability is previewed as incompatible and refused at install.
    let odd = fixture_copy(&tmp.path().join("odd"), |m| {
        m["plugin_id"] = json!("fixture-odd");
        m["capabilities"] = json!(["mcp_tools", "hooks"]);
    })?;
    let odd_source = json!({ "kind": "local_folder", "path": odd });
    let (_, preview) = call(
        &d,
        Method::POST,
        "/api/plugins/preview",
        Some(odd_source.clone()),
    )
    .await?;
    assert_eq!(
        preview.pointer("/compatibility/status"),
        Some(&json!("incompatible"))
    );
    let req = json!({ "source": odd_source, "approved_review_hash": preview["review_hash"] });
    let (status, body) = call(&d, Method::POST, "/api/plugins/install", Some(req)).await?;
    assert_eq!(
        (status, refusal(&body)),
        (StatusCode::UNPROCESSABLE_ENTITY, "incompatible")
    );

    // AC3/AC4 on a Git URL: a local bare repository, pinned at its commit, no clone left behind.
    let work = fixture_copy(&tmp.path().join("work"), |m| {
        m["plugin_id"] = json!("fixture-git")
    })?;
    git(&work, &["init", "-b", "main"])?;
    git(&work, &["add", "."])?;
    git(&work, &["commit", "-m", "v1"])?;
    let commit = git(&work, &["rev-parse", "HEAD"])?;
    let bare = tmp.path().join("plugin.git");
    git(tmp.path(), &["clone", "--bare", "work", "plugin.git"])?;
    let clones = || -> BTreeSet<String> {
        let names = std::fs::read_dir(std::env::temp_dir())
            .into_iter()
            .flatten()
            .flatten();
        names
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| n.starts_with("prometheon-plugin-"))
            .collect()
    };
    let clones_before = clones();
    let git_source = json!({ "kind": "git", "url": format!("file://{}", bare.display()) });
    let (status, preview) = call(
        &d,
        Method::POST,
        "/api/plugins/preview",
        Some(git_source.clone()),
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let req = json!({ "source": git_source, "approved_review_hash": preview["review_hash"] });
    let (status, body) = call(&d, Method::POST, "/api/plugins/install", Some(req)).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body.pointer("/record/pin/commit"), Some(&json!(commit)));
    assert_eq!(clones(), clones_before, "the temporary clone is removed");

    // AC1/AC2/AC5: both are listed as installed and off; the data dir gained only the registry.
    let (_, list) = call(&d, Method::GET, "/api/plugins", None).await?;
    let list: PluginsListResponse = serde_json::from_value(list)?;
    let installed: Vec<_> = list
        .installed
        .iter()
        .map(|e| (e.manifest.plugin_id.as_str(), e.state))
        .collect();
    assert_eq!(
        installed,
        [
            ("fixture-notes", PluginState::Off),
            ("fixture-git", PluginState::Off)
        ]
    );
    let env: Vec<_> = list.installed[0]
        .env
        .iter()
        .map(|v| (v.name.as_str(), v.is_set))
        .collect();
    assert_eq!(
        env,
        [("PATH", true), ("PROMETHEON_FIXTURE_UNSET_VAR", false)]
    );
    let added: Vec<_> = files_under(data.path())
        .difference(&before)
        .cloned()
        .collect();
    assert_eq!(added, [data.path().join("library-sources.json")]);
    d.shutdown().await;
    Ok(())
}
