#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{GitInitPreview, LinkedFolder, Project};
use flow_daemon::{DaemonConfig, RunningDaemon};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

mod support;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

async fn send(
    daemon: &RunningDaemon,
    router: Router,
    method: Method,
    uri: &str,
    body: &Value,
) -> TestResult<(StatusCode, Vec<u8>)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(body)?))?;
    let resp = router.oneshot(req).await?;
    let status = resp.status();
    Ok((status, to_bytes(resp.into_body(), 1 << 20).await?.to_vec()))
}

#[tokio::test]
async fn git_init_previews_without_writing_and_needs_confirm_and_a_writable_folder() -> TestResult {
    let tmp = TempDir::new()?;
    let (root, shared) = (tmp.path().join("proj"), tmp.path().join("shared"));
    tokio::fs::create_dir_all(root.join("web/node_modules/pkg")).await?;
    tokio::fs::create_dir_all(&shared).await?;
    tokio::fs::write(root.join("README.md"), "# Hi\n").await?;
    tokio::fs::write(root.join("web/node_modules/pkg/i.js"), "x").await?;
    let daemon = support::start_daemon_without_clis(support::accepted(DaemonConfig {
        data_dir: tmp.path().join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    }))
    .await?;
    let api = daemon.router();
    let (_, bytes) = send(
        &daemon,
        api.clone(),
        Method::POST,
        "/api/projects",
        &json!({ "name": "A", "description": "", "root_path": root }),
    )
    .await?;
    let project: Project = serde_json::from_slice(&bytes)?;
    let rw_id = project
        .linked_folders
        .first()
        .ok_or("no root folder")?
        .id
        .clone();
    let (_, bytes) = send(
        &daemon,
        api,
        Method::POST,
        &format!("/api/projects/{}/folders", project.id),
        &json!({ "path": shared, "label": "Shared", "is_primary_output": false,
                 "access": "ReadOnly", "description": "" }),
    )
    .await?;
    let ro_id = serde_json::from_slice::<LinkedFolder>(&bytes)?.id;
    // The daemon's own router: proves git_init_router() is merged into build_router.
    let git = daemon.router();

    let (st, bytes) = send(
        &daemon,
        git.clone(),
        Method::POST,
        "/api/folders/git-init/preview",
        &json!({ "folder_id": rw_id }),
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "{}", String::from_utf8_lossy(&bytes));
    let preview: GitInitPreview = serde_json::from_slice(&bytes)?;
    assert_eq!(preview.sample_files, vec!["README.md"]);
    assert_eq!(preview.ignored_count, 2, ".prometheon and node_modules");
    assert_eq!(
        preview.proposed_gitignore,
        Some(vec!["node_modules/".to_owned()])
    );
    assert!(!root.join(".git").exists() && !root.join(".gitignore").exists());

    // (route, folder, body extras, expected field code): nothing is ever initialized.
    let cases = [
        (
            "/api/folders/git-init",
            &rw_id,
            json!({}),
            "confirm_required",
        ),
        (
            "/api/folders/git-init",
            &rw_id,
            json!({ "confirm": false }),
            "confirm_required",
        ),
        (
            "/api/folders/git-init/preview",
            &ro_id,
            json!({}),
            "folder_not_writable",
        ),
        (
            "/api/folders/git-init",
            &ro_id,
            json!({ "confirm": true }),
            "folder_not_writable",
        ),
    ];
    for (uri, folder_id, extra, code) in cases {
        let mut body = json!({ "folder_id": folder_id });
        if let (Some(b), Some(e)) = (body.as_object_mut(), extra.as_object()) {
            b.extend(e.clone());
        }
        let (st, bytes) = send(&daemon, git.clone(), Method::POST, uri, &body).await?;
        let text = String::from_utf8_lossy(&bytes);
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{uri} {body}: {text}");
        assert!(text.contains(code), "{uri} {body}: {text}");
    }
    assert!(!root.join(".git").exists() && !shared.join(".git").exists());
    daemon.shutdown().await;
    Ok(())
}

const ISOLATED_HOME_CHILD: &str = "PROMETHEON_TEST_GIT_INIT_ISOLATED_HOME_CHILD";

/// Runs itself again with an isolated HOME whose `.gitconfig` holds a test-only identity, so the
/// confirmed init never reads or writes the real user's Git config.
#[tokio::test]
async fn confirmed_git_init_commits_the_accepted_gitignore_on_both_paths() -> TestResult {
    let tmp = TempDir::new()?;
    if std::env::var_os(ISOLATED_HOME_CHILD).is_none() {
        let id = "[user]\n\tname = Test Author\n\temail = test@example.invalid\n";
        tokio::fs::write(tmp.path().join(".gitconfig"), id).await?;
        let mut child = tokio::process::Command::new(std::env::current_exe()?);
        child
            .args([
                "--exact",
                "confirmed_git_init_commits_the_accepted_gitignore_on_both_paths",
            ])
            .env(ISOLATED_HOME_CHILD, "1")
            .env("HOME", tmp.path())
            .env("XDG_CONFIG_HOME", tmp.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(std::process::Stdio::null());
        for key in [
            "GIT_AUTHOR_NAME",
            "GIT_AUTHOR_EMAIL",
            "GIT_COMMITTER_NAME",
            "GIT_COMMITTER_EMAIL",
            "EMAIL",
            "GIT_CONFIG_GLOBAL",
            "GIT_CONFIG_PARAMETERS",
            "GIT_CONFIG_COUNT",
        ] {
            child.env_remove(key);
        }
        let out = child.output().await?;
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && text.contains("1 passed"), "{text}");
        return Ok(());
    }
    let (root, saved, routed) = (
        tmp.path().join("proj"),
        tmp.path().join("saved"),
        tmp.path().join("routed"),
    );
    for dir in [&saved, &routed] {
        tokio::fs::create_dir_all(dir.join("node_modules/pkg")).await?;
        tokio::fs::write(dir.join("main.rs"), "fn main() {}\n").await?;
    }
    tokio::fs::create_dir_all(&root).await?;
    let daemon = support::start_daemon_without_clis(support::accepted(DaemonConfig {
        data_dir: tmp.path().join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    }))
    .await?;
    let api = daemon.router();
    let (_, bytes) = send(
        &daemon,
        api.clone(),
        Method::POST,
        "/api/projects",
        &json!({ "name": "A", "description": "", "root_path": root }),
    )
    .await?;
    let project: Project = serde_json::from_slice(&bytes)?;
    let folders = format!("/api/projects/{}/folders", project.id);
    let folder = |path: &std::path::Path, extra: Value| {
        let label = path.file_name().map(|n| n.to_string_lossy().into_owned());
        let mut body = json!({ "path": path, "label": label, "is_primary_output": false,
                               "access": "ReadWrite", "description": "" });
        if let (Some(b), Some(e)) = (body.as_object_mut(), extra.as_object()) {
            b.extend(e.clone());
        }
        body
    };

    // Folder save with confirm_git_init: the whole proposal is accepted.
    let body = folder(
        &saved,
        json!({ "init_git": true, "confirm_git_init": true }),
    );
    let (st, bytes) = send(&daemon, api.clone(), Method::POST, &folders, &body).await?;
    assert_eq!(
        st,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    let linked: LinkedFolder = serde_json::from_slice(&bytes)?;
    assert_eq!(linked.is_git_repo, Some(true));
    assert_eq!(linked.git_branch.as_deref(), Some("main"));
    assert_eq!(
        tokio::fs::read_to_string(saved.join(".gitignore")).await?,
        "node_modules/\n"
    );

    // The route with no accepted lines writes no .gitignore.
    let (_, bytes) = send(
        &daemon,
        api.clone(),
        Method::POST,
        &folders,
        &folder(&routed, json!({})),
    )
    .await?;
    let id = serde_json::from_slice::<LinkedFolder>(&bytes)
        .map_err(|e| format!("{e}: {}", String::from_utf8_lossy(&bytes)))?
        .id;
    let body = json!({ "folder_id": id, "confirm": true, "gitignore": [] });
    let (st, bytes) = send(&daemon, api, Method::POST, "/api/folders/git-init", &body).await?;
    assert_eq!(st, StatusCode::OK, "{}", String::from_utf8_lossy(&bytes));
    assert_eq!(
        serde_json::from_slice::<LinkedFolder>(&bytes)?.is_git_repo,
        Some(true)
    );
    assert!(routed.join(".git").is_dir() && !routed.join(".gitignore").exists());
    for dir in [&saved, &routed] {
        let config = tokio::fs::read_to_string(dir.join(".git/config")).await?;
        assert!(!config.contains("[user]"), "no Git config is written");
    }
    daemon.shutdown().await;
    Ok(())
}

const NO_IDENTITY_CHILD: &str = "PROMETHEON_TEST_GIT_INIT_NO_IDENTITY_CHILD";

/// Runs itself again with an isolated HOME, XDG config, global and system Git config, so no real
/// identity is read: a confirmed init then answers 422 with the `missing_git_identity` code.
#[tokio::test]
async fn git_init_without_an_identity_answers_missing_git_identity() -> TestResult {
    let tmp = TempDir::new()?;
    if std::env::var_os(NO_IDENTITY_CHILD).is_none() {
        let empty = tmp.path().join("empty-gitconfig");
        tokio::fs::write(&empty, "").await?;
        let mut child = tokio::process::Command::new(std::env::current_exe()?);
        child
            .args([
                "--exact",
                "git_init_without_an_identity_answers_missing_git_identity",
            ])
            .env(NO_IDENTITY_CHILD, "1")
            .env("HOME", tmp.path())
            .env("XDG_CONFIG_HOME", tmp.path())
            .env("GIT_CONFIG_GLOBAL", &empty)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(std::process::Stdio::null());
        for key in [
            "GIT_AUTHOR_NAME",
            "GIT_AUTHOR_EMAIL",
            "GIT_COMMITTER_NAME",
            "GIT_COMMITTER_EMAIL",
            "EMAIL",
            "GIT_CONFIG_PARAMETERS",
            "GIT_CONFIG_COUNT",
        ] {
            child.env_remove(key);
        }
        let out = child.output().await?;
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && text.contains("1 passed"), "{text}");
        return Ok(());
    }
    let root = tmp.path().join("proj");
    tokio::fs::create_dir_all(&root).await?;
    tokio::fs::write(root.join("main.rs"), "fn main() {}\n").await?;
    let daemon = support::start_daemon_without_clis(support::accepted(DaemonConfig {
        data_dir: tmp.path().join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    }))
    .await?;
    let api = daemon.router();
    let (_, bytes) = send(
        &daemon,
        api.clone(),
        Method::POST,
        "/api/projects",
        &json!({ "name": "A", "description": "", "root_path": root }),
    )
    .await?;
    let project: Project = serde_json::from_slice(&bytes)?;
    let id = project
        .linked_folders
        .first()
        .ok_or("no root folder")?
        .id
        .clone();
    let body = json!({ "folder_id": id, "confirm": true });
    let (st, bytes) = send(&daemon, api, Method::POST, "/api/folders/git-init", &body).await?;
    let err: Value = serde_json::from_slice(&bytes)?;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{err}");
    let field = err["fields"]
        .as_array()
        .and_then(|f| f.first())
        .ok_or("no field error")?;
    assert_eq!(field["field"], "identity");
    assert_eq!(field["code"], "missing_git_identity");
    assert!(!root.join(".git").exists());
    daemon.shutdown().await;
    Ok(())
}
