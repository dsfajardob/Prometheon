#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! DIFF-03: a card's diff, a window of lines, a raw file and the viewed marks, over two linked
//! Git folders whose session and card branches the test makes with Git itself (no agent runs),
//! so the diff is made by `POST …/diff` and read back by the GET (CHANGES-06).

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
    // Before any branch exists: no diff kept, a plain line (409), none to make: no session
    // branch (409); a query value missing (422).
    let code = |b: &Value| b["fields"][0]["code"].clone();
    let (st, early) = call(&d, Method::GET, &format!("{base}/diff"), Value::Null).await?;
    assert_eq!(
        (st, code(&early), early["detail"].as_str()),
        (
            StatusCode::CONFLICT,
            json!("diff_not_kept"),
            Some("This card's diff is not kept yet: it is made with the card's next change.")
        )
    );
    let (st, early) = call(&d, Method::POST, &format!("{base}/diff"), Value::Null).await?;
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

    // The diff made: the card's branch from its merge base with the session branch; the GET
    // reads it back as it was stored.
    let (st, diff) = call(&d, Method::POST, &format!("{base}/diff"), Value::Null).await?;
    assert_eq!(st, StatusCode::OK, "{diff}");
    let before = snapshot(&watched)?;
    let (_, stored) = call(&d, Method::GET, &format!("{base}/diff"), Value::Null).await?;
    assert_eq!(stored, diff, "the GET reads the stored diff");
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
        Method::POST,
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
        Method::POST,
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
    let (st, behind) = call(&d, Method::GET, &format!("{base}/diff"), Value::Null).await?;
    assert_eq!(
        (st, code(&behind)),
        (StatusCode::CONFLICT, json!("diff_not_kept")),
        "a stored diff behind the card's branch is not served"
    );
    let (_, diff) = call(&d, Method::POST, &format!("{base}/diff"), Value::Null).await?;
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
        Method::POST,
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
    let (st, saved) = call(&d, Method::POST, &format!("{base}/diff"), Value::Null).await?;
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
    // A delete waits in Recently Deleted; its purge takes the marks.
    let purge = format!("/api/retention/purge/session/{sid}");
    let purged = call(&d, Method::DELETE, &purge, Value::Null).await?.0;
    assert_eq!(purged, StatusCode::NO_CONTENT);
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
    let lines = |n: usize, width: usize| -> String {
        (0..n).fold(String::new(), |mut s, i| {
            use std::fmt::Write as _;
            let _ = writeln!(s, "{i:0width$}");
            s
        })
    };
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
    let (st, whole) = call(&d, Method::POST, &base, Value::Null).await?;
    assert_eq!(st, StatusCode::OK, "{whole}");
    let before = snapshot(&watched)?;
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
        let (st, file) = call(&d, Method::POST, &one(path), Value::Null).await?;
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
        let (st, body) = call(&d, Method::POST, &uri, Value::Null).await?;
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
        "a GET or a read of one file wrote to the repository or the store"
    );
    Ok(())
}

#[tokio::test]
async fn a_key_block_in_a_window_of_lines_and_a_key_in_a_path_are_masked() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let repo = ws.path();
    git(repo, &["init", "-q", "-b", "main"])?;
    git(repo, &["commit", "-q", "--allow-empty", "-m", "start"])?;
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
    let uri = format!("/api/sessions/{sid}/cards");
    let (_, with_card) = call(&d, Method::POST, &uri, card).await?;
    let card_id = with_card["cards"][0]["id"].as_str().ok_or("no card")?;
    git(repo, &["branch", &session_branch_name(&sid)])?;
    // A key block (its body lines hold no marker of their own) and a file named by a key.
    let body = [
        "MIIEvQIBADANBgkqhkiG9w0BAQEFAASC",
        "BKcwggSjAgEAAoIBAQC7VJTUt9Us8cKj",
    ];
    let (begin, end) = (
        ["-----BEGIN ", "PRIVATE KEY-----"],
        ["-----END ", "PRIVATE KEY-----"],
    );
    let block = format!(
        "{}\n{}\n{}\n{}\n",
        begin.concat(),
        body[0],
        body[1],
        end.concat()
    );
    let key = format!("{}-test-12345-{}", "sk", "a".repeat(24));
    let named = format!("{key}.txt");
    let files: [(&str, &[u8]); 2] = [("id.pem", block.as_bytes()), (&named, b"x\n")];
    let branch = card_branch_name(&sid, "K-1").ok_or("no branch")?;
    let head = commit_on(repo, &branch, &files)?;
    let base = format!("/api/sessions/{sid}/cards/{card_id}/diff");
    let window = format!("{base}/lines?path=id.pem&commit={head}&start=1&count=10");
    let (st, lines) = call(&d, Method::POST, &window, Value::Null).await?;
    assert_eq!(st, StatusCode::OK, "{lines}");
    assert_eq!(lines["lines"].as_array().map(Vec::len), Some(4), "{lines}");
    for part in body {
        assert!(!lines.to_string().contains(part), "{lines}");
    }
    // A window that starts inside the block, its BEGIN line left out, shows none of its body.
    let inside = format!("{base}/lines?path=id.pem&commit={head}&start=2&count=2");
    let (st, lines) = call(&d, Method::POST, &inside, Value::Null).await?;
    assert_eq!(st, StatusCode::OK, "{lines}");
    assert_eq!(lines["lines"].as_array().map(Vec::len), Some(2), "{lines}");
    for part in body {
        assert!(!lines.to_string().contains(part), "{lines}");
    }
    // One file of the diff: its summary lists every path, masked as the files are.
    let (st, one) = call(
        &d,
        Method::POST,
        &format!("{base}?path=id.pem&commit={head}"),
        Value::Null,
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "{one}");
    assert_eq!(
        one["summary"]["files"].as_array().map(Vec::len),
        Some(2),
        "{one}"
    );
    assert!(!one.to_string().contains(&key), "{one}");
    for part in body {
        assert!(!one.to_string().contains(part), "{one}");
    }
    Ok(())
}

#[tokio::test]
async fn diff_line_budget_missing_paths_submodules_and_untested_errors_stay_clean() -> TestResult {
    let (data, ws, plain) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let repo = ws.path();
    git(repo, &["init", "-q", "-b", "main"])?;
    std::fs::write(repo.join("deleted.txt"), "gone\n")?;
    git(repo, &["add", "-A"])?;
    git(repo, &["commit", "-q", "-m", "start"])?;
    let main_head = git(repo, &["rev-parse", "HEAD"])?;

    let config = DaemonConfig {
        data_dir: data.path().join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = support::start_daemon_without_clis(support::accepted(config)).await?;
    let (_, proj) = call(
        &d,
        Method::POST,
        "/api/projects",
        json!({"name": "P", "description": "", "root_path": repo}),
    )
    .await?;
    let pid = proj["id"].as_str().ok_or("no project")?;
    let f1 = proj["linked_folders"][0]["id"]
        .as_str()
        .ok_or("no folder")?
        .to_owned();
    let (_, pf) = call(&d, Method::POST, &format!("/api/projects/{pid}/folders"), json!({"path": plain.path(), "label": "Plain", "is_primary_output": false, "access": "ReadWrite", "description": ""})).await?;
    let plain_id = pf["id"].as_str().ok_or("no plain folder")?;
    let (_, sess) = call(
        &d,
        Method::POST,
        "/api/sessions",
        json!({"project_id": pid, "title": "S", "brief": "B", "yolo_enabled": false, "turns": []}),
    )
    .await?;
    let sid = SessionId::new(sess["id"].as_str().ok_or("no session")?);
    let (_, card) = call(&d, Method::POST, &format!("/api/sessions/{sid}/cards"), json!({"code": "K-1", "title": "K", "brief": "", "column": "Backlog", "tags": [], "depends_on_codes": [], "folder_id": f1})).await?;
    let card_id = CardId::new(card["cards"][0]["id"].as_str().ok_or("no card")?);
    let (session_branch, card_branch) = (
        session_branch_name(&sid),
        card_branch_name(&sid, "K-1").ok_or("no branch")?,
    );

    git(repo, &["branch", &session_branch])?;
    git(repo, &["switch", "-q", "-c", &card_branch])?;
    std::fs::remove_file(repo.join("deleted.txt"))?;
    std::fs::write(repo.join("added.txt"), "new\n")?;
    let chunk = "a\n".repeat(900);
    for i in 1..=25 {
        std::fs::write(repo.join(format!("f{i:02}.txt")), &chunk)?;
    }
    git(repo, &["add", "-A"])?;
    let gitlink = format!("160000,{main_head},libs/sub");
    git(repo, &["update-index", "--add", "--cacheinfo", &gitlink])?;
    git(repo, &["commit", "-q", "-m", "work"])?;
    let head = git(repo, &["rev-parse", "HEAD"])?;
    git(repo, &["switch", "-q", "main"])?;

    let base = format!("/api/sessions/{sid}/cards/{card_id}");
    let watched = [repo.join(".git"), repo.join(".prometheon")];
    let (repo_abs, plain_abs) = (
        repo.display().to_string(),
        plain.path().display().to_string(),
    );
    let assert_clean = |uri: &str, body: &Value| {
        let text = body.to_string();
        assert!(
            !text.contains("fatal:") && !text.contains(&repo_abs) && !text.contains(&plain_abs),
            "{uri}: {text}"
        );
    };
    let find_file = |d: &Value, path: &str| -> Value {
        d["files"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|f| f["path"] == json!(path))
            .cloned()
            .unwrap_or(Value::Null)
    };

    let (st, diff) = call(&d, Method::POST, &format!("{base}/diff"), Value::Null).await?;
    assert_eq!(st, StatusCode::OK, "{diff}");
    let before = snapshot(&watched)?;
    let files = diff["files"].as_array().ok_or("no files")?;
    assert_eq!(files.len(), 28);
    let total_lines: usize = files
        .iter()
        .flat_map(|f| f["hunks"].as_array().into_iter().flatten())
        .map(|h| h["lines"].as_array().map_or(0, Vec::len))
        .sum();
    assert!(total_lines <= flow_git_cas::diff::MAX_DIFF_LINES);
    let f25 = find_file(&diff, "f25.txt");
    assert_eq!(
        (f25["is_large_or_generated"].clone(), f25["hunks"].is_null()),
        (json!(true), true)
    );
    let f25_hash = f25["patch_hash"].clone();

    let (st, single) = call(
        &d,
        Method::POST,
        &format!("{base}/diff?path=f25.txt&commit={head}"),
        Value::Null,
    )
    .await?;
    assert_eq!(
        (st, single["files"][0]["hunks"].is_array()),
        (StatusCode::OK, true)
    );
    assert_eq!(
        call(
            &d,
            Method::POST,
            &format!("{base}/diff/lines?path=f25.txt&commit={head}&start=1&count=2"),
            Value::Null
        )
        .await?
        .0,
        StatusCode::OK
    );

    // Only pictures are kept with the diff; more lines are read from Git.
    let (get, post) = (Method::GET, Method::POST);
    let kept = "is not a picture kept with the card's diff.";
    let errors = [
        (
            &get,
            format!("{base}/diff/raw?path=f25.txt&commit={head}"),
            StatusCode::NOT_FOUND,
            kept,
        ),
        (
            &get,
            format!("{base}/diff/raw?path=added.txt&commit={main_head}"),
            StatusCode::NOT_FOUND,
            kept,
        ),
        (
            &post,
            format!("{base}/diff/lines?path=added.txt&commit={main_head}&start=1"),
            StatusCode::NOT_FOUND,
            "does not exist at that commit.",
        ),
        (
            &post,
            format!("{base}/diff/lines?path=deleted.txt&commit={head}&start=1"),
            StatusCode::NOT_FOUND,
            "does not exist at that commit.",
        ),
        (
            &get,
            format!("{base}/diff/raw?path=libs/sub&commit={head}"),
            StatusCode::NOT_FOUND,
            kept,
        ),
        (
            &post,
            format!("{base}/diff/lines?path=libs/sub&commit={head}&start=1"),
            StatusCode::CONFLICT,
            "submodule",
        ),
        (
            &get,
            format!("{base}/diff?folder=fld_unknown"),
            StatusCode::NOT_FOUND,
            "not a folder of this session",
        ),
        (
            &get,
            format!("{base}/diff?folder={plain_id}"),
            StatusCode::CONFLICT,
            "not a Git repository",
        ),
    ];
    for (method, uri, expected, needle) in errors {
        let (st, body) = call(&d, method.clone(), &uri, Value::Null).await?;
        assert_eq!(st, expected, "{uri}: {body}");
        assert!(
            body["detail"].as_str().is_some_and(|s| s.contains(needle)),
            "{uri}: {body}"
        );
        assert_clean(&uri, &body);
    }
    assert_eq!(
        snapshot(&watched)?,
        before,
        "a GET route mutated the repo or store"
    );

    // Viewed mark on an unfilled file persists and clears when that file changes.
    let mark = json!({"files": [{"path": "f25.txt", "patch_hash": f25_hash, "viewed": true}]});
    assert_eq!(
        call(&d, Method::PUT, &format!("{base}/viewed-files"), mark)
            .await?
            .0,
        StatusCode::NO_CONTENT
    );
    let (_, diff) = call(&d, Method::GET, &format!("{base}/diff"), Value::Null).await?;
    assert_eq!(find_file(&diff, "f25.txt")["viewed"], json!(true));
    let head2 = commit_on(
        repo,
        &card_branch,
        &[("f25.txt", format!("{chunk}more\n").as_bytes())],
    )?;
    let store = d.state().workspaces.open(repo).await?;
    set_folder_commits(
        &store,
        &sid,
        &card_id,
        vec![CardFolderCommits {
            folder_id: f1,
            reviewed_sha: Some(head),
            merged_base_sha: None,
            merged_head_sha: None,
        }],
    )
    .await?;
    let (_, diff) = call(&d, Method::POST, &format!("{base}/diff"), Value::Null).await?;
    let f25_after = find_file(&diff, "f25.txt");
    assert_eq!(
        (f25_after["viewed"].clone(), f25_after["hunks"].is_null()),
        (json!(false), true)
    );
    let since_uri = format!("{base}/diff?since=last_review");
    let (st, since) = call(&d, Method::POST, &since_uri, Value::Null).await?;
    assert_eq!(
        (st, since["head_sha"].as_str()),
        (StatusCode::OK, Some(head2.as_str()))
    );
    let before_since = snapshot(&watched)?;
    assert_eq!(
        call(&d, Method::GET, &since_uri, Value::Null).await?.1,
        since
    );
    assert_eq!(
        snapshot(&watched)?,
        before_since,
        "GET diff?since=last_review mutated repo or store"
    );

    // Branch gone with nothing merged recorded answers 404 cleanly.
    git(repo, &["branch", "-q", "-D", &card_branch])?;
    let (st, gone) = call(&d, Method::POST, &format!("{base}/diff"), Value::Null).await?;
    assert_eq!(st, StatusCode::NOT_FOUND, "{gone}");
    assert_clean("gone branch", &gone);
    Ok(())
}

#[cfg(unix)]
mod driver_commits {
    use std::{
        os::unix::fs::PermissionsExt,
        path::{Path, PathBuf},
        sync::Arc,
        time::{Duration, Instant},
    };

    use async_trait::async_trait;
    use axum::http::{Method, StatusCode};
    use flow_contracts::{
        BoardColumn, CardFolderCommits, CardReviewEntry, CliProviderDetector, DeliveryOutcome,
        EventFilter, EventPayload, EventStore, FlowConfigFile, FlowEngineBackend as _,
        GateDecision, HarnessDetection, HarnessId, LoginState, MergeOutcome, NewEvent, Session,
        SessionCard, SessionEvent, card_branch_name, session_branch_name,
        session_runtime::OpenGate,
    };
    use flow_daemon::{DaemonConfig, RunningDaemon, WorkspaceLookup};
    use serde_json::{Value, json};

    use super::{TestResult, call, git, support};

    const WAIT: Duration = Duration::from_secs(90);

    struct FakeTeam(PathBuf);

    #[async_trait]
    impl CliProviderDetector for FakeTeam {
        async fn detect(&self) -> Vec<HarnessDetection> {
            let found = |(id, binary): (&str, &str)| HarnessDetection {
                harness_id: HarnessId::new(id),
                installed: true,
                version: Some("1.0.0-fake".to_owned()),
                resolved_path: Some(self.0.join(binary)),
                login: LoginState::SignedIn,
                checked_versions: None,
                checked_version_notice: None,
            };
            [("ClaudeCode", "claude"), ("Codex", "codex")]
                .into_iter()
                .map(found)
                .collect()
        }
    }

    struct Bench {
        _tmp: tempfile::TempDir,
        ws: PathBuf,
        other: Option<PathBuf>,
        f1: String,
        f2: Option<String>,
        d: RunningDaemon,
        sid: String,
    }

    async fn req_ok(d: &RunningDaemon, m: Method, uri: &str, body: Value) -> TestResult<Value> {
        let (status, out) = call(d, m, uri, body).await?;
        if !status.is_success() {
            return Err(format!("{uri}: {status} {out}").into());
        }
        Ok(out)
    }

    async fn bench(second_folder: bool, cards: &[&str]) -> TestResult<Bench> {
        let tmp = tempfile::TempDir::new()?;
        let root = std::fs::canonicalize(tmp.path())?;
        let (bin, ws) = (root.join("bin"), root.join("ws"));
        std::fs::create_dir_all(&bin)?;
        std::fs::create_dir_all(&ws)?;
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
        let fake = std::fs::canonicalize(fixtures.join("fake-standard-team.mjs"))?;
        for binary in ["claude", "codex"] {
            let script = format!("#!/bin/sh\nexec node '{}' \"$@\"\n", fake.display());
            std::fs::write(bin.join(binary), script)?;
            std::fs::set_permissions(bin.join(binary), std::fs::Permissions::from_mode(0o755))?;
        }
        let init_repo = |dir: &Path| -> TestResult {
            git(dir, &["init", "-q", "-b", "main"])?;
            std::fs::write(dir.join("README.md"), "# Notes\n")?;
            git(dir, &["add", "-A"])?;
            git(dir, &["commit", "-q", "-m", "init"])?;
            Ok(())
        };
        init_repo(&ws)?;
        let other = if second_folder {
            let dir = root.join("other");
            std::fs::create_dir_all(&dir)?;
            init_repo(&dir)?;
            Some(dir)
        } else {
            None
        };
        let config = DaemonConfig {
            data_dir: root.join("data"),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        };
        let detector = Arc::new(FakeTeam(bin));
        let d =
            flow_daemon::start_daemon_with_detector(support::accepted(config), detector).await?;
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../definitions/flows/tpl_software_factory.json");
        let mut flow: Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
        flow["flow_id"] = json!("flw_diff_team");
        flow["is_template"] = json!(false);
        flow["turns"][2]["gate"] = json!({"kind": "approve_card"});
        if let Some(review) = flow["turns"][3].as_object_mut() {
            review.insert("output_kind".to_owned(), json!("Any"));
            review.remove("step_mode");
            review.remove("gate");
        }
        let flow_cfg: FlowConfigFile = serde_json::from_value(flow)?;
        let graph = flow_engine::TurnRoundFlowEngine.compile_config_to_graph(&flow_cfg)?;
        req_ok(&d, Method::POST, "/api/flows", serde_json::to_value(graph)?).await?;
        let project = req_ok(
            &d,
            Method::POST,
            "/api/projects",
            json!({"name": "Notes", "description": "", "root_path": ws}),
        )
        .await?;
        let pid = project["id"].as_str().ok_or("no project id")?;
        let f1 = project["linked_folders"][0]["id"]
            .as_str()
            .ok_or("no folder id")?
            .to_owned();
        let f2 = match &other {
            Some(dir) => {
                let body = json!({
                    "path": dir, "label": "Other", "is_primary_output": false,
                    "access": "ReadWrite", "description": ""
                });
                let folder = req_ok(
                    &d,
                    Method::POST,
                    &format!("/api/projects/{pid}/folders"),
                    body,
                )
                .await?;
                Some(folder["id"].as_str().ok_or("no second folder")?.to_owned())
            }
            None => None,
        };
        let req = json!({
            "project_id": pid, "flow_id": "flw_diff_team", "title": "Notes",
            "brief": "A notes app.", "yolo_enabled": false, "turns": [],
            "cards_by": "user", "delivery_policy": "AfterEachCard", "max_rounds": 2
        });
        let sid = req_ok(&d, Method::POST, "/api/sessions", req).await?["id"]
            .as_str()
            .ok_or("no session id")?
            .to_owned();
        for code in cards {
            let card = json!({
                "code": code, "title": format!("Card {code}"), "brief": "Written by the person.",
                "acceptance_criteria": "It works.", "column": "Backlog",
                "tags": ["backend"], "depends_on_codes": [], "folder_id": f1
            });
            req_ok(
                &d,
                Method::POST,
                &format!("/api/sessions/{sid}/cards"),
                card,
            )
            .await?;
        }
        Ok(Bench {
            _tmp: tmp,
            ws,
            other,
            f1,
            f2,
            d,
            sid,
        })
    }

    impl Bench {
        async fn wait(
            &self,
            done: impl Fn(&Session, &[OpenGate]) -> bool,
        ) -> TestResult<(Session, Vec<OpenGate>)> {
            let start = Instant::now();
            loop {
                let uri = format!("/api/sessions/{}", self.sid);
                let s: Session =
                    serde_json::from_value(req_ok(&self.d, Method::GET, &uri, Value::Null).await?)?;
                let WorkspaceLookup::Open(store) =
                    self.d.state().workspaces.lookup(&self.ws).await?
                else {
                    return Err("workspace store not open".into());
                };
                let open: Vec<_> = store
                    .db()
                    .list_gates(Some(&s.id))
                    .await?
                    .into_iter()
                    .filter_map(|(g, o)| o.then_some(g))
                    .collect();
                if done(&s, &open) {
                    return Ok((s, open));
                }
                assert!(start.elapsed() < WAIT, "never reached: {:?}", s.cards);
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }

        async fn events(&self) -> TestResult<Vec<SessionEvent>> {
            let WorkspaceLookup::Open(store) = self.d.state().workspaces.lookup(&self.ws).await?
            else {
                return Err("workspace store not open".into());
            };
            let filter = EventFilter {
                session_id: Some(flow_contracts::SessionId::new(self.sid.as_str())),
                run_id: None,
            };
            let log = store
                .db()
                .event_store()
                .replay(&filter, 0, u32::MAX)
                .await?;
            Ok(log
                .into_iter()
                .filter_map(|e| match e.payload {
                    EventPayload::Session(event) => Some(event),
                    EventPayload::Run(_) => None,
                })
                .collect())
        }

        async fn decide(&self, gate: &OpenGate, decision: GateDecision) -> TestResult {
            let uri = format!("/api/sessions/{}/gates/{}/decide", self.sid, gate.gate_id);
            let body = json!({"expected_version": gate.version, "decision": decision});
            req_ok(&self.d, Method::POST, &uri, body).await.map(drop)
        }
    }

    fn card<'a>(s: &'a Session, code: &str) -> TestResult<&'a SessionCard> {
        Ok(s.cards
            .iter()
            .find(|c| c.code == code)
            .ok_or(format!("no card {code}"))?)
    }

    fn gate_of<'a>(gates: &'a [OpenGate], c: &SessionCard) -> Option<&'a OpenGate> {
        gates.iter().find(|g| g.card_id.as_ref() == Some(&c.id))
    }

    fn file_paths(diff: &Value) -> Vec<String> {
        (diff["files"].as_array().into_iter().flatten())
            .filter_map(|f| f["path"].as_str().map(str::to_owned))
            .collect()
    }

    fn entry_for<'a>(c: &'a SessionCard, folder_id: &str) -> TestResult<&'a CardFolderCommits> {
        Ok(c.folder_commits
            .iter()
            .flatten()
            .find(|e| e.folder_id == folder_id)
            .ok_or(format!("no folder_commits entry for {folder_id}"))?)
    }

    fn worktree_of(repo: &Path, branch: &str) -> TestResult<PathBuf> {
        let out = git(repo, &["worktree", "list", "--porcelain"])?;
        let path = out
            .split("\n\n")
            .find(|blk| blk.contains(branch))
            .and_then(|blk| blk.lines().find_map(|l| l.strip_prefix("worktree ")))
            .ok_or(format!("no worktree for {branch}"))?;
        Ok(PathBuf::from(path))
    }

    fn pre_merge_card(
        repo: &Path,
        session_branch: &str,
        card_branch: &str,
    ) -> TestResult<(String, String, String)> {
        let s_head = git(
            repo,
            &["rev-parse", &format!("refs/heads/{session_branch}")],
        )?;
        let c_head = git(repo, &["rev-parse", &format!("refs/heads/{card_branch}")])?;
        let base = git(repo, &["merge-base", &s_head, &c_head])?;
        let tree = git(repo, &["merge-tree", "--write-tree", &s_head, &c_head])?;
        let commit = git(
            repo,
            &[
                "commit-tree",
                &tree,
                "-p",
                &s_head,
                "-p",
                &c_head,
                "-m",
                "Merge card",
            ],
        )?;
        git(
            repo,
            &[
                "update-ref",
                &format!("refs/heads/{session_branch}"),
                &commit,
                &s_head,
            ],
        )?;
        Ok((commit, base, c_head))
    }

    /// Approval records `merged_base_sha`, `merged_head_sha` and `reviewed_sha` per folder (so
    /// post-merge diff answers the same files with `from_saved_artifact: true`), send-back records
    /// `reviewed_sha` (so `since=last_review` shows only rework's commit), and requeue clears the
    /// card's entries.
    #[tokio::test]
    async fn driver_records_merged_reviewed_two_folders_and_clears_on_requeue() -> TestResult {
        let b = bench(true, &["A", "B"]).await?;
        let outcome = async {
            let both =
                |s: &Session, g: &[OpenGate]| s.cards.iter().all(|c| gate_of(g, c).is_some());
            let (s, gates) = b.wait(both).await?;
            let (a, bc) = (card(&s, "A")?.clone(), card(&s, "B")?.clone());
            let f2 = b.f2.as_deref().ok_or("no f2")?;
            let other = b.other.as_deref().ok_or("no other repo")?;

            // Add a commit on card A's branch in the second linked folder while A waits at its gate.
            let a_branch = card_branch_name(&s.id, "A").ok_or("no branch")?;
            let wt2 = worktree_of(other, &a_branch)?;
            std::fs::write(wt2.join("second.txt"), "from folder 2\n")?;
            git(&wt2, &["add", "-A"])?;
            git(&wt2, &["commit", "-q", "-m", "second folder work"])?;

            let a_diff_base = format!("/api/sessions/{}/cards/{}/diff", b.sid, a.id);
            let before_f1 = req_ok(&b.d, Method::GET, &a_diff_base, Value::Null).await?;
            // Made by hand in the second folder: its diff is made by POST.
            let before_f2 = req_ok(
                &b.d,
                Method::POST,
                &format!("{a_diff_base}?folder={f2}"),
                Value::Null,
            )
            .await?;
            assert!(!file_paths(&before_f1).is_empty());
            assert_eq!(file_paths(&before_f2), vec!["second.txt".to_owned()]);

            // (a) + (c): approve A -> merges in both folders, records both entries, diff matches
            // pre-merge with `from_saved_artifact: true`.
            b.decide(
                gate_of(&gates, &a).ok_or("no gate A")?,
                GateDecision::Approve,
            )
            .await?;
            let a_done = |s: &Session, _: &[OpenGate]| {
                card(s, "A").is_ok_and(|c| c.column == BoardColumn::Done)
            };
            let (s, gates) = b.wait(a_done).await?;
            let a_now = card(&s, "A")?;
            assert_eq!(a_now.folder_commits.as_ref().map(Vec::len), Some(2));
            for (fid, before) in [(b.f1.as_str(), &before_f1), (f2, &before_f2)] {
                let entry = entry_for(a_now, fid)?;
                assert_eq!(
                    entry.merged_base_sha.as_deref(),
                    before["base_sha"].as_str()
                );
                assert_eq!(
                    entry.merged_head_sha.as_deref(),
                    before["head_sha"].as_str()
                );
                assert_eq!(entry.reviewed_sha.as_deref(), before["head_sha"].as_str());
                let after = req_ok(
                    &b.d,
                    Method::GET,
                    &format!("{a_diff_base}?folder={fid}"),
                    Value::Null,
                )
                .await?;
                assert_eq!(after["from_saved_artifact"], json!(true));
                assert_eq!(file_paths(&after), file_paths(before));
            }

            // (d): take back A's deliveries and requeue A -> loses its folder_commits entries.
            let start = Instant::now();
            loop {
                let delivered = b
                    .events()
                    .await?
                    .iter()
                    .filter(|e| {
                        matches!(
                            e,
                            SessionEvent::DeliveryFinished {
                                outcome: DeliveryOutcome::Delivered { .. },
                                ..
                            }
                        )
                    })
                    .count();
                if delivered >= 2 {
                    break;
                }
                assert!(start.elapsed() < WAIT, "A deliveries never finished");
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            let delivs = req_ok(
                &b.d,
                Method::GET,
                &format!("/api/sessions/{}/deliveries", b.sid),
                Value::Null,
            )
            .await?;
            for rec in delivs.as_array().into_iter().flatten() {
                if let Some(did) = rec["delivery_id"].as_str() {
                    req_ok(
                        &b.d,
                        Method::POST,
                        &format!("/api/sessions/{}/deliveries/{did}/take-back", b.sid),
                        Value::Null,
                    )
                    .await?;
                }
            }
            let (st, requeued) = call(
                &b.d,
                Method::POST,
                &format!("/api/sessions/{}/cards/requeue-taken-back", b.sid),
                json!({"card_ids": [a.id]}),
            )
            .await?;
            assert_eq!(st, StatusCode::OK, "{requeued}");
            let s_after: Session = serde_json::from_value(
                req_ok(
                    &b.d,
                    Method::GET,
                    &format!("/api/sessions/{}", b.sid),
                    Value::Null,
                )
                .await?,
            )?;
            let a_requeued = card(&s_after, "A")?;
            assert_eq!(a_requeued.column, BoardColumn::Backlog);
            assert_eq!(a_requeued.folder_commits, None);

            // (b): send B back -> records reviewed_sha -> rework adds 1 commit -> since=last_review
            // shows only that new commit's change.
            let b_diff_base = format!("/api/sessions/{}/cards/{}/diff", b.sid, bc.id);
            let b_before = req_ok(&b.d, Method::GET, &b_diff_base, Value::Null).await?;
            let b_first_head = b_before["head_sha"].as_str().ok_or("no B head")?.to_owned();
            let b_first_files = file_paths(&b_before);
            assert_eq!(b_first_files.len(), 1);
            let b_gate_1 = gate_of(&gates, &bc).ok_or("no gate B")?.clone();
            b.decide(
                &b_gate_1,
                GateDecision::SendBack {
                    note: "Add one more change for review.".to_owned(),
                },
            )
            .await?;
            let b_again = |s: &Session, g: &[OpenGate]| {
                card(s, "B")
                    .is_ok_and(|c| gate_of(g, c).is_some_and(|g| g.gate_id != b_gate_1.gate_id))
            };
            let (s, _) = b.wait(b_again).await?;
            let b_now = card(&s, "B")?;
            let b_entry = entry_for(b_now, &b.f1)?;
            assert_eq!(b_entry.reviewed_sha.as_deref(), Some(b_first_head.as_str()));
            assert_eq!(b_entry.merged_base_sha, None);
            assert_eq!(b_entry.merged_head_sha, None);
            let b_whole = req_ok(&b.d, Method::GET, &b_diff_base, Value::Null).await?;
            let b_since = req_ok(
                &b.d,
                Method::GET,
                &format!("{b_diff_base}?since=last_review"),
                Value::Null,
            )
            .await?;
            assert_eq!(b_since["since_last_review"], json!(true));
            assert_eq!(b_since["from_saved_artifact"], json!(false));
            assert_eq!(b_since["base_sha"].as_str(), Some(b_first_head.as_str()));
            let since_files = file_paths(&b_since);
            assert_eq!(file_paths(&b_whole).len(), 2);
            assert_eq!(since_files.len(), 1);
            assert_ne!(since_files, b_first_files);
            Ok(())
        }
        .await;
        b.d.shutdown().await;
        outcome
    }

    /// Crash recovery (decision 4): when a card's branch is already merged on the session branch
    /// with no `CardMerged::Merged` logged, approval looks up that merge commit, logs `Merged`
    /// with it and records its parent shas; a second pass after a logged `Merged` writes no event.
    #[tokio::test]
    async fn already_merged_branch_recovers_merge_commit_once_and_never_duplicates() -> TestResult {
        let b = bench(false, &["A", "B"]).await?;
        let outcome = async {
            let both =
                |s: &Session, g: &[OpenGate]| s.cards.iter().all(|c| gate_of(g, c).is_some());
            let (s, gates) = b.wait(both).await?;
            let (a, bc) = (card(&s, "A")?.clone(), card(&s, "B")?.clone());
            let session_branch = session_branch_name(&s.id);

            // Card A: already merged in Git, nothing in the event log.
            let a_branch = card_branch_name(&s.id, "A").ok_or("no A branch")?;
            let (m_a, base_a, head_a) = pre_merge_card(&b.ws, &session_branch, &a_branch)?;
            b.decide(
                gate_of(&gates, &a).ok_or("no gate A")?,
                GateDecision::Approve,
            )
            .await?;
            let a_done = |s: &Session, _: &[OpenGate]| {
                card(s, "A").is_ok_and(|c| c.column == BoardColumn::Done)
            };
            let (s, gates) = b.wait(a_done).await?;
            let a_entry = entry_for(card(&s, "A")?, &b.f1)?;
            assert_eq!(a_entry.merged_base_sha.as_deref(), Some(base_a.as_str()));
            assert_eq!(a_entry.merged_head_sha.as_deref(), Some(head_a.as_str()));
            assert_eq!(a_entry.reviewed_sha.as_deref(), Some(head_a.as_str()));
            let a_merges: Vec<_> = b
                .events()
                .await?
                .into_iter()
                .filter_map(|e| {
                    let SessionEvent::CardMerged { card_id, outcome } = e else {
                        return None;
                    };
                    (card_id == a.id).then_some(outcome)
                })
                .collect();
            assert_eq!(
                a_merges,
                vec![MergeOutcome::Merged {
                    commit: m_a.clone()
                }]
            );
            let reviews: Vec<CardReviewEntry> = serde_json::from_value(
                req_ok(
                    &b.d,
                    Method::GET,
                    &format!("/api/sessions/{}/cards/{}/reviews", b.sid, a.id),
                    Value::Null,
                )
                .await?,
            )?;
            assert_eq!(
                reviews
                    .iter()
                    .map(|r| r.merge_commit.as_deref())
                    .collect::<Vec<_>>(),
                vec![Some(m_a.as_str())]
            );
            let a_diff = req_ok(
                &b.d,
                Method::GET,
                &format!("/api/sessions/{}/cards/{}/diff", b.sid, a.id),
                Value::Null,
            )
            .await?;
            assert_eq!(a_diff["from_saved_artifact"], json!(true));
            assert_eq!(a_diff["base_sha"].as_str(), Some(base_a.as_str()));
            assert_eq!(a_diff["head_sha"].as_str(), Some(head_a.as_str()));

            // Card B: already merged in Git AND `CardMerged::Merged` already logged -> approval
            // moves B to Done without writing another `CardMerged` or `NothingToMerge` event.
            let b_branch = card_branch_name(&s.id, "B").ok_or("no B branch")?;
            let (m_b, _, _) = pre_merge_card(&b.ws, &session_branch, &b_branch)?;
            let WorkspaceLookup::Open(store) = b.d.state().workspaces.lookup(&b.ws).await? else {
                return Err("workspace store not open".into());
            };
            store
                .db()
                .event_store()
                .append(NewEvent::session(
                    s.id.clone(),
                    None,
                    SessionEvent::CardMerged {
                        card_id: bc.id.clone(),
                        outcome: MergeOutcome::Merged {
                            commit: m_b.clone(),
                        },
                    },
                ))
                .await?;
            b.decide(
                gate_of(&gates, &bc).ok_or("no gate B")?,
                GateDecision::Approve,
            )
            .await?;
            let b_done = |s: &Session, _: &[OpenGate]| {
                card(s, "B").is_ok_and(|c| c.column == BoardColumn::Done)
            };
            b.wait(b_done).await?;
            let b_merges: Vec<_> = b
                .events()
                .await?
                .into_iter()
                .filter_map(|e| {
                    let SessionEvent::CardMerged { card_id, outcome } = e else {
                        return None;
                    };
                    (card_id == bc.id).then_some(outcome)
                })
                .collect();
            assert_eq!(b_merges, vec![MergeOutcome::Merged { commit: m_b }]);
            Ok(())
        }
        .await;
        b.d.shutdown().await;
        outcome
    }

    /// W7-RETEST with two folders: A commits in both and lands; B has no commit in the second
    /// folder. B's approval says only of the folder B lands work in that it lands without a
    /// re-test (no check command here); of the second folder it says nothing, and nothing is
    /// brought into B's branch there.
    #[tokio::test]
    async fn a_card_with_nothing_in_a_second_folder_is_not_retested_there() -> TestResult {
        let b = bench(true, &["A", "B"]).await?;
        let outcome = async {
            let both =
                |s: &Session, g: &[OpenGate]| s.cards.iter().all(|c| gate_of(g, c).is_some());
            let (s, gates) = b.wait(both).await?;
            let (a, bc) = (card(&s, "A")?.clone(), card(&s, "B")?.clone());
            let other = b.other.as_deref().ok_or("no other repo")?;
            let a_branch = card_branch_name(&s.id, "A").ok_or("no branch")?;
            let wt2 = worktree_of(other, &a_branch)?;
            std::fs::write(wt2.join("second.txt"), "from folder 2\n")?;
            git(&wt2, &["add", "-A"])?;
            git(&wt2, &["commit", "-q", "-m", "second folder work"])?;
            b.decide(
                gate_of(&gates, &a).ok_or("no gate A")?,
                GateDecision::Approve,
            )
            .await?;
            let a_done = |s: &Session, _: &[OpenGate]| {
                card(s, "A").is_ok_and(|c| c.column == BoardColumn::Done)
            };
            let (_, gates) = b.wait(a_done).await?;
            b.decide(
                gate_of(&gates, &bc).ok_or("no gate B")?,
                GateDecision::Approve,
            )
            .await?;
            let b_done = |s: &Session, _: &[OpenGate]| {
                card(s, "B").is_ok_and(|c| c.column == BoardColumn::Done)
            };
            let (s, _) = b.wait(b_done).await?;
            let log = b.events().await?;
            let folders: Vec<&str> = (log.iter())
                .filter_map(|e| {
                    if let SessionEvent::CardRetestStarted {
                        card_id, folder_id, ..
                    }
                    | SessionEvent::CardRetestFinished {
                        card_id, folder_id, ..
                    } = e
                        && card_id == &bc.id
                    {
                        Some(folder_id.as_str())
                    } else {
                        None
                    }
                })
                .collect();
            assert_eq!(folders, [b.f1.as_str()], "{log:?}");
            let b_branch = card_branch_name(&s.id, "B").ok_or("no branch")?;
            assert_eq!(git(other, &["rev-list", "--merges", &b_branch])?, "");
            Ok(())
        }
        .await;
        b.d.shutdown().await;
        outcome
    }
}
