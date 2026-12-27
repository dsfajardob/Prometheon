#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! RETENTION-04, no CLI: rename, archive (hidden from lists, found by search with its mark),
//! the delete preview, a delete that waits 7 days in Recently Deleted and keeps the app's
//! undelivered branches, restore, the permanent purge (branches only on opt-in) and the
//! expired purge the daemon runs, which keeps a removed project's entry for the dashboard.

mod support;

use std::path::Path;

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{SessionId, session_branch_name};
use flow_daemon::{DaemonConfig, RunningDaemon};
use flow_engine::retention_rules::SOFT_DELETE_RETENTION_MS;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

async fn call(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json");
    let body = if body.is_null() {
        Body::empty()
    } else {
        Body::from(body.to_string())
    };
    let resp = d.router().oneshot(req.body(body)?).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 1 << 24).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

fn git(dir: &Path, args: &[&str]) -> TestResult<String> {
    let config = support::test_git_config().ok_or("no sandbox config")?;
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", &config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::null())
        .output()?;
    assert!(out.status.success(), "git {args:?}: {out:?}");
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

/// A daemon with one project on a Git repository (`main`, one commit) and two sessions.
async fn fixture(
    tmp: &TempDir,
) -> TestResult<(RunningDaemon, std::path::PathBuf, String, [String; 2])> {
    let repo = std::fs::canonicalize(tmp.path())?.join("repo");
    std::fs::create_dir_all(&repo)?;
    git(&repo, &["init", "-q", "-b", "main"])?;
    std::fs::write(repo.join("a.txt"), "a\n")?;
    git(&repo, &["add", "-A"])?;
    git(&repo, &["commit", "-q", "-m", "start"])?;
    let config = DaemonConfig {
        data_dir: tmp.path().join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = support::start_daemon_without_clis(support::accepted(config)).await?;
    let project = json!({"name": "Shop", "description": "", "root_path": repo});
    let (status, project) = call(&d, Method::POST, "/api/projects", project).await?;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let pid = project["id"].as_str().ok_or("no project")?.to_owned();
    let mut ids = Vec::new();
    for title in ["Checkout flow", "Search page"] {
        let new = json!({"project_id": pid, "title": title, "brief": "B", "yolo_enabled": false, "turns": []});
        let (status, session) = call(&d, Method::POST, "/api/sessions", new).await?;
        assert!(status.is_success(), "{session}");
        ids.push(session["id"].as_str().ok_or("no session")?.to_owned());
    }
    let sessions: [String; 2] = ids.try_into().map_err(|_| "two sessions")?;
    Ok((d, repo, pid, sessions))
}

fn ids(list: &Value) -> Vec<String> {
    (list.as_array().into_iter().flatten())
        .filter_map(|v| v["id"].as_str().map(str::to_owned))
        .collect()
}

#[tokio::test]
async fn rename_and_archive_hide_from_lists_and_search_finds_them_marked() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, _, pid, [sid, _]) = fixture(&tmp).await?;
    let (_, agents) = call(&d, Method::GET, "/api/agents", Value::Null).await?;
    let agent = agents[0]["id"].as_str().ok_or("no agent")?.to_owned();
    // Rename goes through each one's own update.
    let renamed = json!({"title": "Checkout redo"});
    let (status, body) = call(&d, Method::PATCH, &format!("/api/sessions/{sid}"), renamed).await?;
    assert_eq!(
        (status, body["title"].clone()),
        (StatusCode::OK, json!("Checkout redo"))
    );
    let (_, body) = call(
        &d,
        Method::PATCH,
        &format!("/api/projects/{pid}"),
        json!({"name": "Shop 2"}),
    )
    .await?;
    assert_eq!(body["name"], "Shop 2");

    let on = json!({"archived": true});
    for (kind, id, list) in [
        ("session", &sid, "/api/sessions".to_owned()),
        ("project", &pid, "/api/projects".to_owned()),
        ("agent", &agent, "/api/agents".to_owned()),
    ] {
        let uri = format!("/api/retention/archive/{kind}/{id}");
        assert_eq!(
            call(&d, Method::POST, &uri, on.clone()).await?.0,
            StatusCode::NO_CONTENT,
            "{kind}"
        );
        let (_, hidden) = call(&d, Method::GET, &list, Value::Null).await?;
        assert!(!ids(&hidden).contains(id), "{kind} hidden by default");
        let (_, all) = call(
            &d,
            Method::GET,
            &format!("{list}?include_archived=true"),
            Value::Null,
        )
        .await?;
        let found = (all.as_array().into_iter().flatten()).find(|v| v["id"] == id.as_str());
        assert!(
            found.is_some_and(|v| v["archived_at_utc_ms"].is_i64()),
            "{kind}: {all}"
        );
    }
    let (_, found) = call(&d, Method::GET, "/api/search?q=checkout", Value::Null).await?;
    let hit = (found["hits"].as_array().into_iter().flatten()).find(|h| h["kind"] == "session");
    assert!(
        hit.is_some_and(|h| h["archived_at_utc_ms"].is_i64()),
        "{found}"
    );
    let uri = format!("/api/retention/archive/session/{sid}");
    call(&d, Method::POST, &uri, json!({"archived": false})).await?;
    let (_, back) = call(&d, Method::GET, "/api/sessions", Value::Null).await?;
    assert!(ids(&back).contains(&sid));
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_deleted_session_waits_keeps_its_branch_restores_and_purges() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, repo, pid, [sid, other]) = fixture(&tmp).await?;
    // One undelivered commit on each session's branch.
    for (s, file) in [(&sid, "b.txt"), (&other, "c.txt")] {
        let branch = session_branch_name(&SessionId::new(s.as_str()));
        git(&repo, &["switch", "-q", "-c", &branch])?;
        std::fs::write(repo.join(file), "b\n")?;
        git(&repo, &["add", "-A"])?;
        git(&repo, &["commit", "-q", "-m", "work"])?;
        git(&repo, &["switch", "-q", "main"])?;
    }
    let card = json!({"code": "K-1", "title": "K", "brief": "", "column": "Backlog", "tags": [], "depends_on_codes": []});
    call(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid}/cards"),
        card,
    )
    .await?;

    let (status, preview) = call(
        &d,
        Method::POST,
        &format!("/api/retention/delete-preview/session/{sid}"),
        Value::Null,
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["removed"]["sessions"], 1);
    assert_eq!(preview["removed"]["cards"], 1);
    let branch = session_branch_name(&SessionId::new(sid.as_str()));
    assert_eq!(
        preview["undelivered_branches"],
        json!([{"folder": repo, "branch": branch, "undelivered_commits": 1}])
    );
    assert_eq!(preview["kept_folders"], json!([repo]));
    let (_, whole) = call(
        &d,
        Method::POST,
        &format!("/api/retention/delete-preview/project/{pid}"),
        Value::Null,
    )
    .await?;
    assert_eq!(
        (
            whole["removed"]["sessions"].clone(),
            whole["undelivered_branches"].as_array().map(Vec::len)
        ),
        (json!(2), Some(2))
    );

    let uri = format!("/api/sessions/{sid}");
    assert_eq!(
        call(&d, Method::DELETE, &uri, Value::Null).await?.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        call(&d, Method::GET, &uri, Value::Null).await?.0,
        StatusCode::NOT_FOUND
    );
    let (_, gone) = call(
        &d,
        Method::GET,
        "/api/retention/recently-deleted",
        Value::Null,
    )
    .await?;
    assert_eq!(ids(&gone), std::slice::from_ref(&sid));
    assert_eq!(gone[0]["kind"], "session");
    let until = gone[0]["deleted_at_utc_ms"].as_i64().ok_or("no time")? + SOFT_DELETE_RETENTION_MS;
    assert_eq!(gone[0]["restorable_until_utc_ms"], until);
    assert_eq!(
        git(&repo, &["branch", "--list", &branch])?.trim_start_matches(['*', ' ']),
        branch
    );

    let restore = format!("/api/retention/restore/session/{sid}");
    assert_eq!(
        call(&d, Method::POST, &restore, Value::Null).await?.0,
        StatusCode::NO_CONTENT
    );
    let (status, back) = call(&d, Method::GET, &uri, Value::Null).await?;
    assert_eq!(
        (status, back["cards"].as_array().map(Vec::len)),
        (StatusCode::OK, Some(1))
    );

    // Purged without the opt-in, its branch stays; with it, the other's goes.
    call(&d, Method::DELETE, &uri, Value::Null).await?;
    let purge = format!("/api/retention/purge/session/{sid}");
    assert_eq!(
        call(&d, Method::DELETE, &purge, Value::Null).await?.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        call(&d, Method::DELETE, &purge, Value::Null).await?.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(&d, Method::POST, &restore, Value::Null).await?.0,
        StatusCode::NOT_FOUND
    );
    assert!(
        !git(&repo, &["branch", "--list", &branch])?.is_empty(),
        "kept without the opt-in"
    );
    let other_branch = session_branch_name(&SessionId::new(other.as_str()));
    call(
        &d,
        Method::DELETE,
        &format!("/api/sessions/{other}"),
        Value::Null,
    )
    .await?;
    let purge = format!("/api/retention/purge/session/{other}?delete_branches=true");
    assert_eq!(
        call(&d, Method::DELETE, &purge, Value::Null).await?.0,
        StatusCode::NO_CONTENT
    );
    assert!(
        git(&repo, &["branch", "--list", &other_branch])?.is_empty(),
        "deleted on opt-in"
    );
    assert!(
        repo.join("a.txt").is_file(),
        "the person's folder is untouched"
    );
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn the_expired_purge_takes_what_waited_7_days_once() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, repo, pid, [sid, other]) = fixture(&tmp).await?;
    for s in [&sid, &other] {
        call(
            &d,
            Method::DELETE,
            &format!("/api/sessions/{s}"),
            Value::Null,
        )
        .await?;
    }
    let now = flow_contracts::now_utc_ms();
    // Within 7 days nothing goes; a GET purges nothing either.
    assert_eq!(
        flow_daemon::retention::purge_expired(d.state(), now).await,
        0
    );
    let (_, gone) = call(
        &d,
        Method::GET,
        "/api/retention/recently-deleted",
        Value::Null,
    )
    .await?;
    assert_eq!(ids(&gone).len(), 2);
    let later = now + SOFT_DELETE_RETENTION_MS + 60_000;
    assert_eq!(
        flow_daemon::retention::purge_expired(d.state(), later).await,
        2
    );
    assert_eq!(
        flow_daemon::retention::purge_expired(d.state(), later).await,
        0
    );

    // A project: deleted, restored, deleted again, then forgotten by its purge.
    let uri = format!("/api/projects/{pid}");
    assert_eq!(
        call(&d, Method::DELETE, &uri, Value::Null).await?.0,
        StatusCode::NO_CONTENT
    );
    let (_, gone) = call(
        &d,
        Method::GET,
        "/api/retention/recently-deleted",
        Value::Null,
    )
    .await?;
    assert_eq!(
        (ids(&gone), gone[0]["kind"].clone()),
        (vec![pid.clone()], json!("project"))
    );
    let restore = format!("/api/retention/restore/project/{pid}");
    assert_eq!(
        call(&d, Method::POST, &restore, Value::Null).await?.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        call(&d, Method::GET, &uri, Value::Null).await?.0,
        StatusCode::OK
    );
    call(&d, Method::DELETE, &uri, Value::Null).await?;
    // Past 7 days its entry stays for the consumption dashboard; the person forgets it.
    assert_eq!(
        flow_daemon::retention::purge_expired(d.state(), later).await,
        0
    );
    assert_eq!(d.state().db.list_removed_workspaces().await?.len(), 1);
    let purge = format!("/api/retention/purge/project/{pid}");
    assert_eq!(
        call(&d, Method::DELETE, &purge, Value::Null).await?.0,
        StatusCode::NO_CONTENT
    );
    assert!(d.state().db.list_removed_workspaces().await?.is_empty());
    let (_, gone) = call(
        &d,
        Method::GET,
        "/api/retention/recently-deleted",
        Value::Null,
    )
    .await?;
    assert!(ids(&gone).is_empty(), "{gone}");
    assert!(repo.join("a.txt").is_file() && repo.join(".prometheon").is_dir());
    d.shutdown().await;
    Ok(())
}
