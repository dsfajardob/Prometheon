#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! DIFF-03: a card's diff, a window of lines, a raw file and the viewed marks, over two linked
//! Git folders whose session and card branches the test makes with Git itself (no agent runs).

mod support;

use std::{
    path::{Path, PathBuf},
    time::SystemTime,
};

use axum::{
    body::{Body, to_bytes},
    http::{HeaderMap, Method, Request, StatusCode, header},
};
use flow_contracts::{CardFolderCommits, CardId, SessionId, card_branch_name, session_branch_name};
use flow_daemon::{DaemonConfig, RunningDaemon, WorkspaceStore};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// Every file under `roots`: its path, size and modification time.
fn snapshot(roots: &[PathBuf]) -> TestResult<Vec<(PathBuf, u64, SystemTime)>> {
    let (mut files, mut stack) = (Vec::new(), roots.to_vec());
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let path = entry?.path();
            let meta = std::fs::symlink_metadata(&path)?;
            if meta.is_dir() {
                stack.push(path);
            } else {
                files.push((path, meta.len(), meta.modified()?));
            }
        }
    }
    files.sort();
    Ok(files)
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

/// Commits `files` on `branch` (made from the current branch when new) and goes back to main.
fn commit_on(repo: &Path, branch: &str, files: &[(&str, &[u8])]) -> TestResult<String> {
    let exists = git(repo, &["branch", "--list", branch])?;
    git(
        repo,
        &if exists.is_empty() {
            vec!["switch", "-q", "-c", branch]
        } else {
            vec!["switch", "-q", branch]
        },
    )?;
    for (path, bytes) in files {
        std::fs::write(repo.join(path), bytes)?;
    }
    git(repo, &["add", "-A"])?;
    git(repo, &["commit", "-q", "-m", "work"])?;
    let head = git(repo, &["rev-parse", "HEAD"])?;
    git(repo, &["switch", "-q", "main"])?;
    Ok(head)
}

async fn send(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Value,
) -> TestResult<(StatusCode, HeaderMap, Vec<u8>)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(if body.is_null() {
            Body::empty()
        } else {
            Body::from(body.to_string())
        })?;
    let resp = d.router().oneshot(req).await?;
    let (status, headers) = (resp.status(), resp.headers().clone());
    Ok((
        status,
        headers,
        to_bytes(resp.into_body(), 4 << 20).await?.to_vec(),
    ))
}

async fn call(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let (status, _, bytes) = send(d, method, uri, body).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

/// Writes the card's `folder_commits` into the stored session, as the driver will (DIFF-06).
async fn set_folder_commits(
    store: &WorkspaceStore,
    sid: &SessionId,
    card: &CardId,
    commits: Vec<CardFolderCommits>,
) -> TestResult {
    let mut session = store
        .db()
        .get_session(sid, None)
        .await?
        .ok_or("no session")?;
    let read = session.updated_at_utc_ms;
    let found = session
        .cards
        .iter_mut()
        .find(|c| &c.id == card)
        .ok_or("no card")?;
    found.folder_commits = Some(commits);
    store.db().update_session(&session, read).await?;
    Ok(())
}

#[tokio::test]
async fn a_cards_diff_lines_raw_file_and_viewed_marks_are_served() -> TestResult {
    let (data, ws, other) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let mut main_heads = Vec::new();
    for repo in [ws.path(), other.path()] {
        git(repo, &["init", "-q", "-b", "main"])?;
        std::fs::write(repo.join("a.txt"), "1\n2\n3\n4\n5\n")?;
        git(repo, &["add", "-A"])?;
        git(repo, &["commit", "-q", "-m", "start"])?;
        main_heads.push(git(repo, &["rev-parse", "HEAD"])?);
    }
    let config = DaemonConfig {
        data_dir: data.path().join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = support::start_daemon_without_clis(support::accepted(config)).await?;
    let (_, project) = call(
        &d,
        Method::POST,
        "/api/projects",
        json!({"name": "P", "description": "", "root_path": ws.path()}),
    )
    .await?;
    let pid = project["id"].as_str().ok_or("no project")?;
    let f1 = project["linked_folders"][0]["id"]
        .as_str()
        .ok_or("no folder")?
        .to_owned();
    let second = json!({"path": other.path(), "label": "Other", "is_primary_output": false, "access": "ReadWrite", "description": ""});
    let (_, folder) = call(
        &d,
        Method::POST,
        &format!("/api/projects/{pid}/folders"),
        second,
    )
    .await?;
    let f2 = folder["id"].as_str().ok_or("no second folder")?.to_owned();
    let new_session =
        json!({"project_id": pid, "title": "S", "brief": "B", "yolo_enabled": false, "turns": []});
    let (st, session) = call(&d, Method::POST, "/api/sessions", new_session.clone()).await?;
    assert!(st.is_success(), "{session}");
    let (_, other_session) = call(&d, Method::POST, "/api/sessions", new_session).await?;
    let sid = SessionId::new(session["id"].as_str().ok_or("no session")?);
    let card = json!({"code": "K-1", "title": "K", "brief": "", "column": "Backlog", "tags": [], "depends_on_codes": [], "folder_id": f1});
    let (st, with_card) = call(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid}/cards"),
        card,
    )
    .await?;
    assert!(st.is_success(), "{with_card}");
    let card_id = CardId::new(with_card["cards"][0]["id"].as_str().ok_or("no card")?);
    let (session_branch, card_branch) = (
        session_branch_name(&sid),
        card_branch_name(&sid, "K-1").ok_or("no branch")?,
    );
    let base = format!("/api/sessions/{sid}/cards/{card_id}");
    // Before any branch exists: no session branch (409); a query value missing (422).
    let (st, early) = call(&d, Method::GET, &format!("{base}/diff"), Value::Null).await?;
    let code = |b: &Value| b["fields"][0]["code"].clone();
    assert_eq!(
        (st, code(&early)),
        (StatusCode::CONFLICT, json!("no_session_branch"))
    );
    let (st, early) = call(
        &d,
        Method::GET,
        &format!("{base}/diff/raw?path=a.txt"),
        Value::Null,
    )
    .await?;
    assert_eq!(
        (st, code(&early)),
        (StatusCode::UNPROCESSABLE_ENTITY, json!("bad_query"))
    );
    let png: &[u8] = b"\x89PNG\r\n\x1a\n\0\0";
    let mut first_heads = Vec::new();
    for repo in [ws.path(), other.path()] {
        git(repo, &["branch", &session_branch])?;
        git(repo, &["switch", "-q", &session_branch])?;
        first_heads.push(commit_on(
            repo,
            &card_branch,
            &[("a.txt", b"1\n2\nthree\n4\n5\n"), ("i.png", png)],
        )?);
    }
    let watched = [
        ws.path().join(".git"),
        other.path().join(".git"),
        ws.path().join(".prometheon"),
    ];
    let before = snapshot(&watched)?;

    // The live diff: the card's branch from its merge base with the session branch.
    let (st, diff) = call(&d, Method::GET, &format!("{base}/diff"), Value::Null).await?;
    assert_eq!(st, StatusCode::OK, "{diff}");
    assert_eq!(
        (diff["base_sha"].as_str(), diff["head_sha"].as_str()),
        (Some(main_heads[0].as_str()), Some(first_heads[0].as_str()))
    );
    assert_eq!(
        (
            diff["since_last_review"].clone(),
            diff["from_saved_artifact"].clone()
        ),
        (json!(false), json!(false))
    );
    let paths = |d: &Value| {
        (d["files"].as_array().into_iter().flatten())
            .map(|f| (f["path"].clone(), f["viewed"].clone()))
            .collect::<Vec<_>>()
    };
    let summary: Vec<Value> = (diff["summary"]["files"].as_array().into_iter().flatten())
        .map(|f| f["path"].clone())
        .collect();
    assert_eq!(
        paths(&diff),
        [
            (json!("a.txt"), json!(false)),
            (json!("i.png"), json!(false))
        ]
    );
    assert_eq!(summary, [json!("a.txt"), json!("i.png")]);
    let hash = diff["files"][0]["patch_hash"].clone();

    // A window of lines, the raw file's headers, and another commit.
    let head = &first_heads[0];
    let (st, lines) = call(
        &d,
        Method::GET,
        &format!("{base}/diff/lines?path=a.txt&commit={head}&start=3&count=2"),
        Value::Null,
    )
    .await?;
    let texts: Vec<Value> = (lines["lines"].as_array().into_iter().flatten())
        .map(|l| l["text"].clone())
        .collect();
    assert_eq!(
        (st, texts),
        (StatusCode::OK, vec![json!("three"), json!("4")])
    );
    let (st, headers, bytes) = send(
        &d,
        Method::GET,
        &format!("{base}/diff/raw?path=i.png&commit={head}"),
        Value::Null,
    )
    .await?;
    let h = |name: header::HeaderName| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    assert_eq!((st, bytes.as_slice()), (StatusCode::OK, png));
    assert_eq!(
        [
            h(header::CONTENT_TYPE),
            h(header::CONTENT_SECURITY_POLICY),
            h(header::X_CONTENT_TYPE_OPTIONS)
        ],
        [
            Some("image/png".to_owned()),
            Some("sandbox".to_owned()),
            Some("nosniff".to_owned())
        ]
    );
    let stale = "0".repeat(40);
    let (st, refused) = call(
        &d,
        Method::GET,
        &format!("{base}/diff/raw?path=i.png&commit={stale}"),
        Value::Null,
    )
    .await?;
    assert_eq!(
        (st, refused["fields"][0]["code"].clone()),
        (StatusCode::CONFLICT, json!("diff_changed"))
    );
    assert_eq!(
        snapshot(&watched)?,
        before,
        "a GET wrote to the repository or the store"
    );

    // A mark: set, kept, refused for another hash, and in the other folder only its own.
    let mark = |h: &Value| json!({"files": [{"path": "a.txt", "patch_hash": h, "viewed": true}]});
    let (st, _) = call(
        &d,
        Method::PUT,
        &format!("{base}/viewed-files"),
        mark(&hash),
    )
    .await?;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let (st, refused) = call(
        &d,
        Method::PUT,
        &format!("{base}/viewed-files"),
        mark(&json!("ff")),
    )
    .await?;
    assert_eq!(
        (st, refused["fields"][0]["code"].clone()),
        (StatusCode::CONFLICT, json!("diff_changed"))
    );
    let (_, diff) = call(&d, Method::GET, &format!("{base}/diff"), Value::Null).await?;
    assert_eq!(paths(&diff)[0], (json!("a.txt"), json!(true)));
    let (_, in_other) = call(
        &d,
        Method::GET,
        &format!("{base}/diff?folder={f2}"),
        Value::Null,
    )
    .await?;
    assert_eq!(
        paths(&in_other)[0],
        (json!("a.txt"), json!(false)),
        "the same path in another folder"
    );

    // A send-back changes the patch: the mark no longer holds.
    let second_head = commit_on(
        ws.path(),
        &card_branch,
        &[("a.txt", b"1\n2\nthree\nfour\n5\n")],
    )?;
    let (_, diff) = call(&d, Method::GET, &format!("{base}/diff"), Value::Null).await?;
    assert_eq!(
        (diff["head_sha"].as_str(), paths(&diff)[0].clone()),
        (Some(second_head.as_str()), (json!("a.txt"), json!(false)))
    );

    // Since the last review: from the commit the review saw.
    let store = d.state().workspaces.open(ws.path()).await?;
    let reviewed = CardFolderCommits {
        folder_id: f1.clone(),
        reviewed_sha: Some(head.clone()),
        merged_base_sha: None,
        merged_head_sha: None,
    };
    set_folder_commits(&store, &sid, &card_id, vec![reviewed.clone()]).await?;
    let (_, since) = call(
        &d,
        Method::GET,
        &format!("{base}/diff?since=last_review"),
        Value::Null,
    )
    .await?;
    assert_eq!(
        (
            since["base_sha"].as_str(),
            since["since_last_review"].clone(),
            paths(&since).len()
        ),
        (Some(head.as_str()), json!(true), 1)
    );

    // Merged: the branch is gone and the recorded pair is read instead.
    let merged = CardFolderCommits {
        merged_base_sha: Some(main_heads[0].clone()),
        merged_head_sha: Some(head.clone()),
        ..reviewed
    };
    set_folder_commits(&store, &sid, &card_id, vec![merged]).await?;
    git(ws.path(), &["branch", "-q", "-D", &card_branch])?;
    let (st, saved) = call(&d, Method::GET, &format!("{base}/diff"), Value::Null).await?;
    assert_eq!(
        (
            st,
            saved["from_saved_artifact"].clone(),
            saved["head_sha"].as_str()
        ),
        (StatusCode::OK, json!(true), Some(head.as_str()))
    );

    // Another session's card is not found; deleting the session removes its marks.
    let foreign = format!(
        "/api/sessions/{}/cards/{card_id}/diff",
        other_session["id"].as_str().ok_or("no session")?
    );
    assert_eq!(
        call(&d, Method::GET, &foreign, Value::Null).await?.0,
        StatusCode::NOT_FOUND
    );
    let (_, in_other) = call(
        &d,
        Method::GET,
        &format!("{base}/diff?folder={f2}"),
        Value::Null,
    )
    .await?;
    let (st, _) = call(
        &d,
        Method::PUT,
        &format!("{base}/viewed-files?folder={f2}"),
        mark(&in_other["files"][0]["patch_hash"]),
    )
    .await?;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let marks = || store.db().card_file_views(&card_id, &f2);
    assert_eq!(marks().await?.len(), 1);
    assert_eq!(
        call(
            &d,
            Method::DELETE,
            &format!("/api/sessions/{sid}"),
            Value::Null
        )
        .await?
        .0,
        StatusCode::NO_CONTENT
    );
    assert!(marks().await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn one_large_or_generated_file_of_a_cards_diff_loads_by_path() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let repo = ws.path();
    git(repo, &["init", "-q", "-b", "main"])?;
    std::fs::write(repo.join(".gitattributes"), "gen.txt linguist-generated\n")?;
    git(repo, &["add", "-A"])?;
    git(repo, &["commit", "-q", "-m", "start"])?;
    let config = DaemonConfig {
        data_dir: data.path().join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = support::start_daemon_without_clis(support::accepted(config)).await?;
    let project = json!({"name": "P", "description": "", "root_path": repo});
    let (_, project) = call(&d, Method::POST, "/api/projects", project).await?;
    let new_session = json!({"project_id": project["id"], "title": "S", "brief": "B", "yolo_enabled": false, "turns": []});
    let (_, session) = call(&d, Method::POST, "/api/sessions", new_session).await?;
    let sid = SessionId::new(session["id"].as_str().ok_or("no session")?);
    let card = json!({"code": "K-1", "title": "K", "brief": "", "column": "Backlog", "tags": [], "depends_on_codes": []});
    let (_, with_card) = call(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid}/cards"),
        card,
    )
    .await?;
    let card_id = with_card["cards"][0]["id"]
        .as_str()
        .ok_or("no card")?
        .to_owned();
    git(repo, &["branch", &session_branch_name(&sid)])?;
    let lines =
        |n: usize, width: usize| -> String { (0..n).map(|i| format!("{i:0width$}\n")).collect() };
    let (big, huge) = (lines(1_500, 8), lines(60_000, 80));
    let files: [(&str, &[u8]); 4] = [
        ("big.txt", big.as_bytes()),
        ("gen.txt", b"made\n"),
        ("huge.txt", huge.as_bytes()),
        ("i.png", b"\x89PNG\r\n\x1a\n\0\0"),
    ];
    let branch = card_branch_name(&sid, "K-1").ok_or("no branch")?;
    let head = commit_on(repo, &branch, &files)?;
    let base = format!("/api/sessions/{sid}/cards/{card_id}/diff");
    let watched = [repo.join(".git"), repo.join(".prometheon")];
    let before = snapshot(&watched)?;
    let (st, whole) = call(&d, Method::GET, &base, Value::Null).await?;
    assert_eq!(st, StatusCode::OK, "{whole}");
    let hunks = |d: &Value| {
        (d["files"].as_array().into_iter().flatten())
            .map(|f| (f["path"].clone(), f["hunks"].is_array()))
            .collect::<Vec<_>>()
    };
    let none = |p: &str| (json!(p), false);
    let listed = vec![
        none("big.txt"),
        none("gen.txt"),
        none("huge.txt"),
        none("i.png"),
    ];
    assert_eq!(
        hunks(&whole),
        listed,
        "the whole diff leaves their hunks out"
    );
    let one = |path: &str| format!("{base}?path={path}&commit={head}");
    for path in ["big.txt", "gen.txt"] {
        let (st, file) = call(&d, Method::GET, &one(path), Value::Null).await?;
        assert_eq!(
            (st, hunks(&file)),
            (StatusCode::OK, vec![(json!(path), true)])
        );
        let (mut file, mut rest) = (file, whole.clone());
        for v in [&mut file, &mut rest] {
            v.as_object_mut().ok_or("no object")?.remove("files");
        }
        assert_eq!(file, rest, "every other field as for the whole diff");
    }
    let refusals = [
        (
            one("huge.txt"),
            StatusCode::CONFLICT,
            "diff_unavailable",
            "This file's changes are too large to show here.",
        ),
        (
            one("i.png"),
            StatusCode::CONFLICT,
            "diff_unavailable",
            "This is a binary file; its changes cannot be shown as text.",
        ),
        (
            one("nope.txt"),
            StatusCode::NOT_FOUND,
            "",
            "'nope.txt' is not a file of the card's diff.",
        ),
        (
            format!("{base}?path=big.txt"),
            StatusCode::UNPROCESSABLE_ENTITY,
            "commit_required",
            "",
        ),
        (
            format!("{base}?path=../x&commit={head}"),
            StatusCode::UNPROCESSABLE_ENTITY,
            "path_not_safe",
            "",
        ),
        (
            format!("{base}?path=big.txt&commit={}", "0".repeat(40)),
            StatusCode::CONFLICT,
            "diff_changed",
            "",
        ),
    ];
    for (uri, status, code, sentence) in refusals {
        let (st, body) = call(&d, Method::GET, &uri, Value::Null).await?;
        assert_eq!(st, status, "{uri}: {body}");
        if !code.is_empty() {
            assert_eq!(body["fields"][0]["code"], json!(code), "{uri}");
        }
        if !sentence.is_empty() {
            assert_eq!(body["detail"], json!(sentence), "{uri}: {body}");
        }
    }
    let (_, again) = call(&d, Method::GET, &base, Value::Null).await?;
    assert_eq!(again, whole, "the whole diff is the same answer");
    assert_eq!(
        snapshot(&watched)?,
        before,
        "a GET wrote to the repository or the store"
    );
    Ok(())
}
