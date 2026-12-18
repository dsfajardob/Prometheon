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
use flow_daemon::{DaemonConfig, RunningDaemon, git_init_routes::git_init_router, start_daemon};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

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
    let daemon = start_daemon(DaemonConfig {
        data_dir: tmp.path().join("data"),
        port: 0,
        ..DaemonConfig::default()
    })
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
    let git = Router::new()
        .nest("/api", git_init_router())
        .with_state(daemon.state().clone());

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
