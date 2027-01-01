#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! A branch the person asks for in the new-session dialog (`folder_new_branches`) is made when
//! the session starts, at its start branch's commit, and becomes the folder's target; the
//! person's checkout is never switched. A name Git or the app would refuse, one that exists, a
//! start that is not a branch and a folder that is not a Git repository are refused with the
//! folder's field named, and nothing is written. Real git with a sandboxed global config; no CLI.

mod support;

use std::{path::Path, process::Stdio, sync::Arc};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{CliProviderDetector, HarnessDetection};
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon_with_detector};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct NoClis;

#[async_trait::async_trait]
impl CliProviderDetector for NoClis {
    async fn detect(&self) -> Vec<HarnessDetection> {
        Vec::new()
    }
}

/// git with the sandbox global config, never the developer's.
fn git(dir: &Path, args: &[&str]) -> TestResult<String> {
    let config = support::test_git_config().ok_or("no sandbox config")?;
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", &config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("HOME", config.parent().ok_or("no sandbox home")?)
        .stdin(Stdio::null())
        .output()?;
    assert!(out.status.success(), "git {args:?}: {out:?}");
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

async fn send(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))?;
    let response = daemon.router().oneshot(request).await?;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1 << 22).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

async fn daemon_with_project(
    data: &Path,
    root: &Path,
) -> TestResult<(RunningDaemon, Value, String)> {
    let config = DaemonConfig {
        data_dir: data.to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let daemon = start_daemon_with_detector(support::accepted(config), Arc::new(NoClis)).await?;
    let body = json!({ "name": "Shop", "description": "", "root_path": root });
    let (status, project) = send(&daemon, Method::POST, "/api/projects", body).await?;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let folder = project["linked_folders"][0]["id"]
        .as_str()
        .ok_or("no folder")?
        .to_owned();
    Ok((daemon, project, folder))
}

fn launch(project: &Value, folder: &str, extra: Value) -> Value {
    let mut body = json!({ "project_id": project["id"], "title": "S", "brief": "B",
        "yolo_enabled": false, "turns": [],
        "folder_bindings": [{ "folder_id": folder, "target_branch": null }] });
    if let (Some(body), Some(extra)) = (body.as_object_mut(), extra.as_object()) {
        body.extend(extra.clone());
    }
    body
}

#[tokio::test]
async fn a_new_branch_is_made_at_its_start_and_becomes_the_target() -> TestResult {
    let (tmp, data) = (TempDir::new()?, TempDir::new()?);
    let root = tmp.path().join("shop");
    std::fs::create_dir_all(&root)?;
    git(&root, &["init", "-b", "main"])?;
    std::fs::write(root.join("README.md"), "# Shop\n")?;
    git(&root, &["add", "-A"])?;
    git(&root, &["commit", "-m", "init"])?;
    git(&root, &["branch", "develop"])?;
    std::fs::write(root.join("README.md"), "# Shop 2\n")?;
    git(&root, &["commit", "-am", "two"])?;
    git(&root, &["branch", "prometheon/session-0000aaaa"])?;
    let (daemon, project, folder) = daemon_with_project(data.path(), &root).await?;
    let refs = || {
        git(
            &root,
            &["for-each-ref", "--format=%(refname) %(objectname)"],
        )
    };
    let (refs_before, head_before) = (refs()?, git(&root, &["symbolic-ref", "HEAD"])?);

    // Each refusal names the folder's field and writes nothing.
    let asked = |name: &str, start: &str| json!({ "folder_new_branches": { &folder: { "name": name, "start_from": start } } });
    for (extra, code) in [
        (asked("--force", "develop"), "invalid_branch_name"),
        (asked("-b", "develop"), "invalid_branch_name"),
        (asked("my branch", "develop"), "invalid_branch_name"),
        (asked("a..b", "develop"), "invalid_branch_name"),
        (asked("HEAD", "develop"), "invalid_branch_name"),
        (asked("", "develop"), "branch_name_required"),
        (asked("prometheon/mine", "develop"), "app_branch_name"),
        (asked("develop", "main"), "branch_exists"),
        (asked("MAIN", "develop"), "branch_exists"),
        (asked("main/next", "develop"), "branch_name_clash"),
        (asked("feature", "nope"), "start_branch_not_found"),
        (
            asked("feature", "--upload-pack=touch x"),
            "start_branch_not_found",
        ),
        (
            asked("feature", "prometheon/session-0000aaaa"),
            "start_branch_not_found",
        ),
    ] {
        let (status, body) = send(
            &daemon,
            Method::POST,
            "/api/sessions",
            launch(&project, &folder, extra.clone()),
        )
        .await?;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{extra} {body}");
        assert_eq!(
            body["fields"][0]["field"],
            format!("folder_new_branches.{folder}"),
            "{body}"
        );
        assert_eq!(body["fields"][0]["code"], code, "{extra} {body}");
    }
    // One target per folder: an existing branch and a new one together are refused.
    let mut twice = asked("feature", "develop");
    twice["folder_target_branches"] = json!({ &folder: "develop" });
    let (status, body) = send(
        &daemon,
        Method::POST,
        "/api/sessions",
        launch(&project, &folder, twice),
    )
    .await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["fields"][0]["code"], "target_chosen_twice", "{body}");
    let mut outside = asked("feature", "develop");
    outside["folder_new_branches"] =
        json!({ "fld_other": { "name": "feature", "start_from": "develop" } });
    let (status, body) = send(
        &daemon,
        Method::POST,
        "/api/sessions",
        launch(&project, &folder, outside),
    )
    .await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["fields"][0]["code"], "folder_not_in_session", "{body}");
    assert_eq!(refs()?, refs_before);
    assert!(!root.join("x").exists());

    let (status, session) = send(
        &daemon,
        Method::POST,
        "/api/sessions",
        launch(&project, &folder, asked(" feature/login ", "develop")),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED, "{session}");
    assert_eq!(
        session["folder_bindings"][0]["target_branch"],
        "feature/login"
    );
    assert_eq!(
        git(&root, &["rev-parse", "refs/heads/feature/login"])?,
        git(&root, &["rev-parse", "develop"])?
    );
    // The person's checkout stays where it was.
    assert_eq!(git(&root, &["symbolic-ref", "HEAD"])?, head_before);
    assert!(git(&root, &["status", "--porcelain"])?.is_empty());

    // Asking again for a branch that exists by now is refused.
    let (status, body) = send(
        &daemon,
        Method::POST,
        "/api/sessions",
        launch(&project, &folder, asked("feature/login", "main")),
    )
    .await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["fields"][0]["code"], "branch_exists", "{body}");
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_folder_that_is_not_a_git_repository_has_no_branch_to_make() -> TestResult {
    let (tmp, data) = (TempDir::new()?, TempDir::new()?);
    let root = tmp.path().join("notes");
    std::fs::create_dir_all(&root)?;
    std::fs::write(root.join("notes.md"), "notes\n")?;
    let (daemon, project, folder) = daemon_with_project(data.path(), &root).await?;
    let extra =
        json!({ "folder_new_branches": { &folder: { "name": "feature", "start_from": "main" } } });
    let (status, body) = send(
        &daemon,
        Method::POST,
        "/api/sessions",
        launch(&project, &folder, extra),
    )
    .await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body["fields"][0]["field"],
        format!("folder_new_branches.{folder}"),
        "{body}"
    );
    assert_eq!(body["fields"][0]["code"], "not_git", "{body}");
    assert!(!root.join(".git").exists());
    daemon.shutdown().await;
    Ok(())
}
