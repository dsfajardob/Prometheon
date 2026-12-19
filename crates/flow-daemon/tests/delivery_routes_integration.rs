#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! DOCUMENTS-04: a session's private documents, their sync with the repository (off unless the
//! project turns it on) and the all-or-nothing copy to the project. Real git with a sandboxed
//! global config; no CLI runs.

mod support;

use std::{path::Path, process::Stdio, sync::Arc};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    CliProviderDetector, DeliveryDriver, FolderAccessMode, HarnessDetection, LinkedFolder,
    OutputContract, ProjectSettings, SessionEvent, SessionFolderBinding, SessionId, WorkspacePaths,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon,
    session_storage::{DocumentSync, SessionStorage},
    start_daemon_with_detector,
};
use flow_git_cas::{GitDeliveryDriver, IdentityEnv, SharedRepoLocks};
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

fn repo(dir: &Path) -> TestResult {
    std::fs::create_dir_all(dir)?;
    git(dir, &["init", "-b", "main"])?;
    std::fs::write(dir.join("README.md"), "# Repo\n")?;
    git(dir, &["add", "-A"])?;
    git(dir, &["commit", "-m", "init"])?;
    Ok(())
}

/// What a session must never change in the user's repository with sync off.
fn fingerprint(dir: &Path) -> TestResult<(String, String, String)> {
    Ok((
        git(dir, &["rev-parse", "main"])?,
        git(dir, &["status", "--porcelain", "--ignored"])?,
        git(dir, &["for-each-ref", "--format=%(refname)"])?,
    ))
}

#[tokio::test]
async fn documents_stay_private_when_off_and_round_trip_on_the_session_branch() -> TestResult {
    let (tmp, sid) = (TempDir::new()?, SessionId::new("ses_docs"));
    let (code, workspace) = (tmp.path().join("code"), tmp.path().join("ws"));
    repo(&code)?;
    let storage = SessionStorage::of(&WorkspacePaths::of(&workspace), &sid)?;
    storage.write_doc("spec.md", Some(b"v1")).await?;
    assert!(storage.write_doc("../escape.md", Some(b"x")).await.is_err());
    let folder = LinkedFolder {
        id: "fld_code".to_owned(),
        path: code.clone(),
        label: "code".to_owned(),
        is_primary_output: true,
        access: FolderAccessMode::ReadWrite,
        is_writable_on_disk: true,
        git_branch: Some("main".to_owned()),
        description: String::new(),
        default_target_branch: None,
        check_command: None,
        hooks_enabled: None,
        allow_submodule_commits: None,
        ignored_files_to_copy: None,
        is_git_repo: Some(true),
        link_status: None,
    };
    let contracts = vec![OutputContract::Text {
        expected_files: vec!["spec.md".to_owned()],
    }];
    let driver = GitDeliveryDriver::new(SharedRepoLocks::default()).with_identity_env(
        IdentityEnv::Sandbox {
            global_config: support::test_git_config().ok_or("no sandbox config")?,
        },
    );
    let branch = driver
        .ensure_session_branch(&code, &sid, "main", None)
        .await?;
    let bindings = [SessionFolderBinding {
        folder_id: folder.id.clone(),
        target_branch: Some("main".to_owned()),
        session_branch: Some(branch.name.clone()),
    }];
    let before = fingerprint(&code)?;
    let head = before.0.clone();

    // Off (the default): nothing goes in, out or back.
    let off = DocumentSync {
        settings: ProjectSettings::default().documents()?,
        folders: vec![folder.clone()],
        contracts: contracts.clone(),
    };
    assert!(off.documents_in(&storage).await.is_none());
    let out = off.documents_out(&storage, &driver, &sid, &bindings, "Docs");
    assert!(out.await.is_none());
    assert!(off.documents_back(&storage, &code, &head).await.is_none());
    assert_eq!(fingerprint(&code)?, before);

    // On: committed onto the session branch only; the checkout and `main` stay as they were.
    let on = DocumentSync {
        settings: ProjectSettings {
            documents_of_record: Some(true),
            ..ProjectSettings::default()
        }
        .documents()?,
        ..off
    };
    let out = on.documents_out(&storage, &driver, &sid, &bindings, "Docs");
    let Some(SessionEvent::DocumentsSynced {
        written,
        commit,
        error,
        ..
    }) = out.await
    else {
        return Err("no sync event".into());
    };
    assert_eq!((written, error), (vec!["docs/spec.md".to_owned()], None));
    let commit = commit.ok_or("no commit")?;
    assert_eq!(
        git(&code, &["show", &format!("{commit}:docs/spec.md")])?,
        "v1"
    );
    assert_eq!(git(&code, &["rev-parse", "main"])?, head);
    assert_eq!(git(&code, &["status", "--porcelain"])?, "");

    // A card changes the document on the session branch: it comes back into the session.
    let wt = tmp.path().join("card");
    git(
        &code,
        &["worktree", "add", wt.to_str().ok_or("path")?, &branch.name],
    )?;
    std::fs::write(wt.join("docs/spec.md"), "v2")?;
    git(&wt, &["commit", "-am", "card"])?;
    let merged = git(&wt, &["rev-parse", "HEAD"])?;
    let (_, changed) = (on.documents_back(&storage, &code, &merged).await).ok_or("no change")?;
    assert_eq!(changed, vec![("spec.md".to_owned(), Some(b"v2".to_vec()))]);
    assert_eq!(
        storage.read_docs().await?.get("spec.md"),
        Some(&b"v2".to_vec())
    );
    Ok(())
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

#[tokio::test]
async fn copy_to_project_is_all_or_nothing_and_asks_before_replacing() -> TestResult {
    let (tmp, data) = (TempDir::new()?, TempDir::new()?);
    let root = tmp.path().join("shop");
    repo(&root)?;
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let daemon = start_daemon_with_detector(config, Arc::new(NoClis)).await?;
    let body = json!({ "name": "Shop", "description": "", "root_path": root });
    let (_, project) = send(&daemon, Method::POST, "/api/projects", body).await?;
    let folder_id = project["linked_folders"][0]["id"]
        .as_str()
        .ok_or("no folder")?
        .to_owned();
    let body = json!({ "project_id": project["id"], "title": "S", "brief": "B", "yolo_enabled": false, "turns": [] });
    let (_, session) = send(&daemon, Method::POST, "/api/sessions", body).await?;
    let sid = SessionId::new(session["id"].as_str().ok_or("no session")?);
    let storage = SessionStorage::of(&WorkspacePaths::of(&root), &sid)?;
    storage.write_doc("spec.md", Some(b"# Spec")).await?;
    storage.write_doc("notes.md", Some(b"# Notes")).await?;
    std::fs::create_dir_all(root.join("docs"))?;
    std::fs::write(root.join("docs/spec.md"), "mine")?;
    let head = git(&root, &["rev-parse", "HEAD"])?;

    let (status, listed) = send(
        &daemon,
        Method::GET,
        &format!("/api/sessions/{sid}/documents"),
        Value::Null,
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(listed.as_array().map(Vec::len), Some(2), "{listed}");

    let uri = format!("/api/sessions/{sid}/copy-to-project");
    for (confirm, expected) in [
        (json!(null), StatusCode::CONFLICT),
        (json!(["docs/notes.md"]), StatusCode::CONFLICT),
        (json!(["docs/spec.md"]), StatusCode::OK),
    ] {
        let first = !root.join("docs/notes.md").exists();
        let body = json!({ "folder_id": folder_id, "confirm_overwrite": confirm });
        let (status, answer) = send(&daemon, Method::POST, &uri, body).await?;
        assert_eq!(status, expected, "{answer}");
        if status == StatusCode::CONFLICT {
            assert!(first, "a refused copy wrote nothing");
            assert_eq!(answer["existing_paths"], json!(["docs/spec.md"]));
            assert_eq!(std::fs::read_to_string(root.join("docs/spec.md"))?, "mine");
            assert!(!root.join("docs/notes.md").exists());
        }
    }
    assert_eq!(
        std::fs::read_to_string(root.join("docs/spec.md"))?,
        "# Spec"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("docs/notes.md"))?,
        "# Notes"
    );
    assert_eq!(
        git(&root, &["rev-parse", "HEAD"])?,
        head,
        "left uncommitted"
    );

    // A link on the way is refused, and nothing is written through it.
    #[cfg(unix)]
    {
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(&outside)?;
        std::os::unix::fs::symlink(&outside, root.join("linked"))?;
        let body = json!({ "folder_id": folder_id, "target_subdir": "linked" });
        let (status, _) = send(&daemon, Method::POST, &uri, body).await?;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(std::fs::read_dir(&outside)?.count(), 0);
    }
    daemon.shutdown().await;
    Ok(())
}
