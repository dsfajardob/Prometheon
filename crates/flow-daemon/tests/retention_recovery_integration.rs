#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! RETENTION-04, no CLI: rename, archive (hidden from lists, found by search with its mark;
//! refused for a session that has not ended), the delete preview, a delete that waits 7 days in
//! Recently Deleted and keeps the app's undelivered branches, restore, the permanent purge
//! (only the branches chosen at the delete, only of the project's own sessions and runs; every
//! row of the session and its runs, then its blobs) and the expired purge the daemon runs,
//! which keeps a removed project's entry for the dashboard.

mod support;

use std::path::Path;

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{AssetKind, AssetStore as _, NodeId, SessionId, session_branch_name};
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

/// A Git repository at `dir` on `main` with one commit.
fn repo_at(dir: &Path) -> TestResult {
    std::fs::create_dir_all(dir)?;
    git(dir, &["init", "-q", "-b", "main"])?;
    std::fs::write(dir.join("a.txt"), "a\n")?;
    git(dir, &["add", "-A"])?;
    git(dir, &["commit", "-q", "-m", "start"])?;
    Ok(())
}

/// The branch `branch` in `repo` with one commit `main` does not reach.
fn undelivered(repo: &Path, branch: &str, file: &str) -> TestResult {
    git(repo, &["switch", "-q", "-c", branch])?;
    std::fs::write(repo.join(file), "b\n")?;
    git(repo, &["add", "-A"])?;
    git(repo, &["commit", "-q", "-m", "work"])?;
    git(repo, &["switch", "-q", "main"])?;
    Ok(())
}

/// A daemon with one project on a Git repository (`main`, one commit) and two sessions.
async fn fixture(
    tmp: &TempDir,
) -> TestResult<(RunningDaemon, std::path::PathBuf, String, [String; 2])> {
    let repo = std::fs::canonicalize(tmp.path())?.join("repo");
    repo_at(&repo)?;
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
    // A session that has not ended is not archived (it would run unseen).
    let uri = format!("/api/retention/archive/session/{sid}");
    let (status, refused) = call(&d, Method::POST, &uri, on.clone()).await?;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    call(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid}/cancel"),
        Value::Null,
    )
    .await?;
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
    // A page leaves archived sessions out before its limit: with the newest archived and three
    // live ones, a page of two still says there is more.
    for title in ["Third", "Fourth"] {
        let new = json!({"project_id": pid, "title": title, "brief": "B", "yolo_enabled": false, "turns": []});
        call(&d, Method::POST, "/api/sessions", new).await?;
    }
    call(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid}/cancel"),
        Value::Null,
    )
    .await?;
    let (_, page) = call(&d, Method::GET, "/api/sessions?limit=2", Value::Null).await?;
    assert_eq!(page["items"].as_array().map(Vec::len), Some(2), "{page}");
    assert!(page["next_cursor"].is_string(), "{page}");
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
    // Branches are chosen at the delete, only from the preview's list, and go at the purge.
    let other_branch = session_branch_name(&SessionId::new(other.as_str()));
    let uri = format!("/api/sessions/{other}");
    let not_listed = json!({"delete_branches": [{"folder": repo, "branch": branch}]});
    let (status, refused) = call(&d, Method::DELETE, &uri, not_listed).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    let chosen = json!({"delete_branches": [{"folder": repo, "branch": other_branch}]});
    assert_eq!(
        call(&d, Method::DELETE, &uri, chosen).await?.0,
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
        gone[0]["delete_branches"],
        json!([{"folder": repo, "branch": other_branch}])
    );
    assert!(!git(&repo, &["branch", "--list", &other_branch])?.is_empty());
    // The old opt-in no longer widens anything: the purge deletes the choice.
    let purge = format!("/api/retention/purge/session/{other}?delete_branches=true");
    assert_eq!(
        call(&d, Method::DELETE, &purge, Value::Null).await?.0,
        StatusCode::NO_CONTENT
    );
    assert!(
        git(&repo, &["branch", "--list", &other_branch])?.is_empty(),
        "deleted as chosen"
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

/// `sql` run on `store` with `binds`, one after the other.
async fn exec(
    store: &flow_daemon::workspace_stores::WorkspaceStore,
    sql: &'static str,
    binds: &[&str],
) -> TestResult {
    let mut query = sqlx::query(sql);
    for bind in binds {
        query = query.bind(*bind);
    }
    query.execute(store.db().pool()).await?;
    Ok(())
}

#[tokio::test]
async fn a_purge_leaves_no_row_of_the_session_or_its_runs_and_frees_their_blobs() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, repo, _, [sid, _]) = fixture(&tmp).await?;
    let store = d.state().workspaces.open(&repo).await?;
    // A prompt only the session's agent run names, stored two days ago.
    let cas = store.asset_store();
    let made = NodeId::new("n");
    let prompt = cas
        .put_bytes(
            b"the purged prompt",
            "p.txt",
            AssetKind::Text,
            "text/plain",
            &made,
        )
        .await?;
    let two_days = std::time::Duration::from_secs(2 * 24 * 3600);
    let when = std::time::SystemTime::now() - two_days;
    std::fs::File::open(cas.blob_path(&prompt.hash)?)?.set_modified(when)?;
    let (run, inv) = ("run-purged-1", "inv-purged-1");
    exec(
        &store,
        "INSERT INTO runs (id, flow_id, flow_snapshot_json, status, started_at_ms) \
         VALUES (?1, 'f', '{}', 'Completed', 0)",
        &[run],
    )
    .await?;
    exec(
        &store,
        "INSERT INTO node_runs (run_id, node_id, iteration, status, quota_json, outputs_json) \
         VALUES (?1, 'n', 0, 'Completed', '{}', '{}')",
        &[run],
    )
    .await?;
    exec(
        &store,
        "INSERT INTO invocations (id, run_id, node_id, agent_id, started_at_utc_ms, \
         session_id, prompt_blob_hash) VALUES (?1, ?2, 'n', 'a', 0, ?3, ?4)",
        &[inv, run, &sid, prompt.hash.as_str()],
    )
    .await?;
    exec(
        &store,
        "INSERT INTO events (ts_utc_ms, session_id, run_id, kind, payload_json) \
         VALUES (0, ?1, ?2, 'x', '{}'), (0, NULL, ?2, 'y', '{}')",
        &[&sid, run],
    )
    .await?;
    exec(
        &store,
        "INSERT INTO prompt_parts (invocation_id, ordinal, run_id, node_id, session_id, \
         agent_id, section, source, origin, token_count, count_method, char_count, created_at_ms) \
         VALUES (?1, 0, ?2, 'n', ?3, 'a', 's', 's', 'o', 1, 'c', 1, 0)",
        &[inv, run, &sid],
    )
    .await?;
    exec(
        &store,
        "INSERT INTO tool_calls (id, invocation_id, seq, tool, args_json, \
         result_preview, started_at_utc_ms, duration_ms) VALUES ('t1', ?1, 0, 'x', '{}', '', 0, 0)",
        &[inv],
    )
    .await?;
    exec(
        &store,
        "INSERT INTO session_gate_decisions (gate_id, session_id, version, \
         decision_json, decided_at_utc_ms) VALUES ('g1', ?1, 1, '{}', 0)",
        &[&sid],
    )
    .await?;

    call(
        &d,
        Method::DELETE,
        &format!("/api/sessions/{sid}"),
        Value::Null,
    )
    .await?;
    let purge = format!("/api/retention/purge/session/{sid}");
    assert_eq!(
        call(&d, Method::DELETE, &purge, Value::Null).await?.0,
        StatusCode::NO_CONTENT
    );

    // No row names the session, its run or its agent run, but its kept day totals and measures.
    let pool = store.db().pool();
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' \
         AND name NOT LIKE 'search_index%' AND name NOT IN ('usage_kept', 'session_measures')",
    )
    .fetch_all(pool)
    .await?;
    let mut left = Vec::new();
    for table in tables {
        let columns: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info(?1)")
            .bind(&table)
            .fetch_all(pool)
            .await?;
        for column in columns {
            for needle in [sid.as_str(), run, inv] {
                let sql = format!(
                    "SELECT COUNT(*) FROM \"{table}\" WHERE instr(CAST(\"{column}\" AS TEXT), ?1) > 0"
                );
                let n: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
                    .bind(needle)
                    .fetch_one(pool)
                    .await?;
                if n > 0 {
                    left.push(format!("{table}.{column} names {needle}"));
                }
            }
        }
    }
    assert!(left.is_empty(), "{left:?}");
    let (_, swept) = call(&d, Method::POST, "/api/storage/gc", Value::Null).await?;
    assert_eq!(swept["blobs_removed"], 1, "{swept}");
    assert!(cas.blob_path(&prompt.hash).is_err());
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_project_names_only_its_own_branches_and_its_purge_deletes_only_those_chosen()
-> TestResult {
    let tmp = TempDir::new()?;
    let (d, repo, pid, [sid, other]) = fixture(&tmp).await?;
    let mut branches = Vec::new();
    for (s, file) in [(&sid, "b.txt"), (&other, "c.txt")] {
        let branch = session_branch_name(&SessionId::new(s.as_str()));
        git(&repo, &["switch", "-q", "-c", &branch])?;
        std::fs::write(repo.join(file), "b\n")?;
        git(&repo, &["add", "-A"])?;
        git(&repo, &["commit", "-q", "-m", "work"])?;
        git(&repo, &["switch", "-q", "main"])?;
        branches.push(branch);
    }
    // Project B lives in a folder inside A's repository: A's branches are not B's.
    let inner = repo.join("inner");
    std::fs::create_dir_all(&inner)?;
    let new = json!({"name": "Inner", "description": "", "root_path": inner});
    let (status, inner_project) = call(&d, Method::POST, "/api/projects", new).await?;
    assert_eq!(status, StatusCode::CREATED, "{inner_project}");
    let inner_id = inner_project["id"].as_str().ok_or("no project")?.to_owned();
    let uri = format!("/api/retention/delete-preview/project/{inner_id}");
    let (_, preview) = call(&d, Method::POST, &uri, Value::Null).await?;
    assert_eq!(preview["undelivered_branches"], json!([]), "{preview}");
    let uri = format!("/api/projects/{inner_id}");
    let theirs = json!({"delete_branches": [{"folder": repo, "branch": branches[0]}]});
    let (status, refused) = call(&d, Method::DELETE, &uri, theirs).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");

    // A's own delete chooses one of its two; the purge deletes that one only.
    let uri = format!("/api/projects/{pid}");
    let chosen = json!({"delete_branches": [{"folder": repo, "branch": branches[0]}]});
    assert_eq!(
        call(&d, Method::DELETE, &uri, chosen).await?.0,
        StatusCode::NO_CONTENT
    );
    let purge = format!("/api/retention/purge/project/{pid}");
    assert_eq!(
        call(&d, Method::DELETE, &purge, Value::Null).await?.0,
        StatusCode::NO_CONTENT
    );
    assert!(git(&repo, &["branch", "--list", &branches[0]])?.is_empty());
    assert!(!git(&repo, &["branch", "--list", &branches[1]])?.is_empty());
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_branch_chosen_in_one_folder_is_deleted_there_only() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, repo, pid, [sid, _]) = fixture(&tmp).await?;
    // A second Git folder of the project: the session's branch name is the same in both.
    let second = repo.with_file_name("second");
    repo_at(&second)?;
    let folder = json!({"path": second, "label": "Second", "is_primary_output": false, "access": "ReadWrite", "description": ""});
    let uri = format!("/api/projects/{pid}/folders");
    let (status, body) = call(&d, Method::POST, &uri, folder).await?;
    assert!(status.is_success(), "{body}");
    let branch = session_branch_name(&SessionId::new(sid.as_str()));
    for dir in [&repo, &second] {
        undelivered(dir, &branch, "b.txt")?;
    }
    let uri = format!("/api/retention/delete-preview/session/{sid}");
    let (_, preview) = call(&d, Method::POST, &uri, Value::Null).await?;
    let listed = preview["undelivered_branches"]
        .as_array()
        .ok_or("no list")?;
    let folders: std::collections::BTreeSet<&str> =
        listed.iter().filter_map(|b| b["folder"].as_str()).collect();
    assert_eq!(folders.len(), 2, "{preview}");
    assert!(listed.iter().all(|b| b["branch"] == json!(branch)));

    // The tick on the second folder's row only: the purge deletes it there and keeps the other.
    let chosen = json!([{"folder": second, "branch": branch}]);
    let uri = format!("/api/sessions/{sid}");
    let body = json!({"delete_branches": chosen});
    assert_eq!(
        call(&d, Method::DELETE, &uri, body).await?.0,
        StatusCode::NO_CONTENT
    );
    let (_, gone) = call(
        &d,
        Method::GET,
        "/api/retention/recently-deleted",
        Value::Null,
    )
    .await?;
    assert_eq!(gone[0]["delete_branches"], chosen);
    let purge = format!("/api/retention/purge/session/{sid}");
    assert_eq!(
        call(&d, Method::DELETE, &purge, Value::Null).await?.0,
        StatusCode::NO_CONTENT
    );
    assert!(git(&second, &["branch", "--list", &branch])?.is_empty());
    assert!(
        !git(&repo, &["branch", "--list", &branch])?.is_empty(),
        "the unticked folder keeps its branch"
    );
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn the_expired_purge_of_a_removed_project_deletes_its_chosen_branches() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, repo, pid, [sid, other]) = fixture(&tmp).await?;
    let names = [&sid, &other].map(|s| session_branch_name(&SessionId::new(s.as_str())));
    for (name, file) in names.iter().zip(["b.txt", "c.txt"]) {
        undelivered(&repo, name, file)?;
    }
    let chosen = json!({"delete_branches": [{"folder": repo, "branch": names[0]}]});
    let uri = format!("/api/projects/{pid}");
    assert_eq!(
        call(&d, Method::DELETE, &uri, chosen).await?.0,
        StatusCode::NO_CONTENT
    );
    let later = flow_contracts::now_utc_ms() + SOFT_DELETE_RETENTION_MS + 60_000;
    flow_daemon::retention::purge_expired(d.state(), later).await;
    assert!(git(&repo, &["branch", "--list", &names[0]])?.is_empty());
    assert!(!git(&repo, &["branch", "--list", &names[1]])?.is_empty());
    // Its entry stays for the dashboard, its choice spent: a second run deletes nothing more.
    assert_eq!(d.state().db.list_removed_workspaces().await?.len(), 1);
    // The 7-day purge never deletes a project's records (FIX-018-RECORDS).
    assert!(repo.join(".prometheon/store.db").is_file());
    let pid = flow_contracts::ProjectId::new(&pid);
    assert!(d.state().db.removed_delete_branches(&pid).await?.is_empty());
    d.shutdown().await;
    Ok(())
}

/// The project of `fixture`, deleted: it waits in Recently Deleted.
async fn removed(d: &RunningDaemon, pid: &str) -> TestResult<String> {
    let uri = format!("/api/projects/{pid}");
    assert_eq!(
        call(d, Method::DELETE, &uri, Value::Null).await?.0,
        StatusCode::NO_CONTENT
    );
    Ok(format!("/api/retention/purge/project/{pid}"))
}

#[cfg(unix)]
#[tokio::test]
async fn a_purge_asked_to_deletes_only_the_records_and_follows_no_link() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, repo, pid, _) = fixture(&tmp).await?;
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(&outside)?;
    std::fs::write(outside.join("keep.txt"), "mine")?;
    std::os::unix::fs::symlink(&outside, repo.join(".prometheon/linked"))?;
    let exclude = repo.join(".git/info/exclude");
    let text = std::fs::read_to_string(&exclude)?;
    assert!(text.lines().any(|l| l == ".prometheon/"), "{text}");
    std::fs::write(&exclude, format!("*.log\n{text}"))?;
    let purge = removed(&d, &pid).await?;
    // Recently Deleted names its folder, and the preview counts what its records hold.
    let list = "/api/retention/recently-deleted";
    let (_, gone) = call(&d, Method::GET, list, Value::Null).await?;
    assert_eq!(gone[0]["folder"], json!(repo));
    let uri = format!("/api/retention/delete-preview/project/{pid}");
    let (status, preview) = call(&d, Method::POST, &uri, Value::Null).await?;
    assert_eq!(
        (status, &preview["removed"]["sessions"]),
        (StatusCode::OK, &json!(2))
    );
    let ask = json!({"delete_records": true});
    assert_eq!(
        call(&d, Method::DELETE, &purge, ask).await?.0,
        StatusCode::NO_CONTENT
    );
    assert!(std::fs::symlink_metadata(repo.join(".prometheon")).is_err());
    assert!(repo.join("a.txt").is_file() && outside.join("keep.txt").is_file());
    let text = std::fs::read_to_string(&exclude)?;
    assert!(text.lines().any(|l| l == "*.log"), "{text}");
    assert!(!text.lines().any(|l| l == ".prometheon/"), "{text}");
    assert!(d.state().db.list_removed_workspaces().await?.is_empty());
    d.shutdown().await;
    Ok(())
}

/// A purge asked to delete the records of `purge`: its status and body.
async fn purge_records(d: &RunningDaemon, purge: &str) -> TestResult<(StatusCode, Value)> {
    call(d, Method::DELETE, purge, json!({"delete_records": true})).await
}

/// `(status, first field code)` of a refusal.
fn refused(answer: &(StatusCode, Value)) -> (StatusCode, Value) {
    (answer.0, answer.1["fields"][0]["code"].clone())
}

fn not_this_project() -> (StatusCode, Value) {
    (StatusCode::CONFLICT, json!("records_not_this_project"))
}

/// A second live project at `dir` (created if missing).
async fn second_project(d: &RunningDaemon, dir: &Path, name: &str) -> TestResult<String> {
    std::fs::create_dir_all(dir)?;
    let new = json!({"name": name, "description": "", "root_path": dir});
    let (status, project) = call(d, Method::POST, "/api/projects", new).await?;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    Ok(project["id"].as_str().ok_or("no project")?.to_owned())
}

/// A linked `.prometheon` resolves outside the folder: refused, the link and its target kept.
#[cfg(unix)]
#[tokio::test]
async fn a_linked_records_folder_is_refused_and_kept() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, repo, pid, _) = fixture(&tmp).await?;
    let purge = removed(&d, &pid).await?;
    let elsewhere = tmp.path().join("elsewhere");
    std::fs::rename(repo.join(".prometheon"), &elsewhere)?;
    std::os::unix::fs::symlink(&elsewhere, repo.join(".prometheon"))?;
    assert_eq!(
        refused(&purge_records(&d, &purge).await?),
        not_this_project()
    );
    assert!(std::fs::symlink_metadata(repo.join(".prometheon"))?.is_symlink());
    assert!(elsewhere.join("store.db").is_file());
    d.shutdown().await;
    Ok(())
}

/// Review B2: the deleted project's path now links to another live project's folder.
#[cfg(unix)]
#[tokio::test]
async fn a_project_path_that_now_links_to_another_project_is_refused() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, repo, pid, _) = fixture(&tmp).await?;
    let other = std::fs::canonicalize(tmp.path())?.join("other");
    let other_id = second_project(&d, &other, "Other").await?;
    let purge = removed(&d, &pid).await?;
    std::fs::rename(&repo, tmp.path().join("moved"))?;
    std::os::unix::fs::symlink(&other, &repo)?;
    assert_eq!(
        refused(&purge_records(&d, &purge).await?),
        not_this_project()
    );
    assert!(other.join(".prometheon/store.db").is_file());
    assert!(tmp.path().join("moved/.prometheon/store.db").is_file());
    let uri = format!("/api/projects/{other_id}");
    assert_eq!(
        call(&d, Method::GET, &uri, Value::Null).await?.0,
        StatusCode::OK
    );
    d.shutdown().await;
    Ok(())
}

/// A store that does not name this project's folder is not its records.
#[tokio::test]
async fn a_store_that_names_another_folder_is_refused() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, repo, pid, _) = fixture(&tmp).await?;
    let store = d.state().workspaces.open(&repo).await?;
    exec(
        &store,
        "UPDATE project_linked_folders SET path = ?1",
        &["/elsewhere"],
    )
    .await?;
    drop(store);
    let purge = removed(&d, &pid).await?;
    assert_eq!(
        refused(&purge_records(&d, &purge).await?),
        not_this_project()
    );
    assert!(repo.join(".prometheon/store.db").is_file());
    d.shutdown().await;
    Ok(())
}

/// Review B2: the app's data folder inside the project's records.
#[tokio::test]
async fn records_that_hold_the_app_data_folder_are_refused() -> TestResult {
    let tmp = TempDir::new()?;
    let repo = std::fs::canonicalize(tmp.path())?.join("repo");
    repo_at(&repo)?;
    let data = repo.join(".prometheon/data");
    let config = DaemonConfig {
        data_dir: data.clone(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = support::start_daemon_without_clis(support::accepted(config)).await?;
    let pid = second_project(&d, &repo, "Shop").await?;
    let purge = removed(&d, &pid).await?;
    assert_eq!(
        refused(&purge_records(&d, &purge).await?),
        not_this_project()
    );
    assert!(data.join("state.db").is_file() && repo.join(".prometheon/store.db").is_file());
    d.shutdown().await;
    Ok(())
}

/// Only a JSON object (or nothing) is a purge body: `[true]` sets no flag.
#[tokio::test]
async fn a_purge_body_that_is_not_an_object_is_refused() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, repo, pid, _) = fixture(&tmp).await?;
    let purge = removed(&d, &pid).await?;
    for body in [json!([true]), json!(true), json!("x")] {
        let (status, answer) = call(&d, Method::DELETE, &purge, body).await?;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{answer}");
    }
    assert!(repo.join(".prometheon/store.db").is_file());
    assert_eq!(d.state().db.list_removed_workspaces().await?.len(), 1);
    d.shutdown().await;
    Ok(())
}

/// Another daemon holding the folder lock: refused, nothing deleted.
#[tokio::test]
async fn records_locked_by_another_daemon_are_refused() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, repo, pid, _) = fixture(&tmp).await?;
    let purge = removed(&d, &pid).await?;
    let held = flow_daemon::lock::acquire_dir_lock(&repo.join(".prometheon"))?;
    let answer = purge_records(&d, &purge).await?;
    assert_eq!(
        refused(&answer),
        (StatusCode::CONFLICT, json!("workspace_locked"))
    );
    assert!(repo.join(".prometheon/store.db").is_file());
    drop(held);
    d.shutdown().await;
    Ok(())
}

/// The exclude line stays while another project of the same repository needs it: one in a
/// subfolder, one in a linked worktree (which shares the main checkout's exclude file).
#[tokio::test]
async fn the_exclude_line_stays_for_another_project_of_the_repository() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, repo, _, _) = fixture(&tmp).await?;
    let exclude = repo.join(".git/info/exclude");
    let sub = second_project(&d, &repo.join("sub"), "Sub").await?;
    let purge = removed(&d, &sub).await?;
    assert_eq!(purge_records(&d, &purge).await?.0, StatusCode::NO_CONTENT);
    assert!(
        std::fs::read_to_string(&exclude)?
            .lines()
            .any(|l| l == ".prometheon/")
    );
    let linked = std::fs::canonicalize(tmp.path())?.join("linked");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "side",
            linked.to_str().ok_or("path")?,
        ],
    )?;
    let side = second_project(&d, &linked, "Side").await?;
    let purge = removed(&d, &side).await?;
    assert_eq!(purge_records(&d, &purge).await?.0, StatusCode::NO_CONTENT);
    assert!(!linked.join(".prometheon").exists());
    assert!(
        std::fs::read_to_string(&exclude)?
            .lines()
            .any(|l| l == ".prometheon/")
    );
    assert!(git(&repo, &["status", "--porcelain"])?.is_empty());
    d.shutdown().await;
    Ok(())
}

/// Git forgets the worktrees that were inside the records, so their branches can be used.
#[tokio::test]
async fn git_forgets_the_worktrees_that_were_in_the_records() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, repo, pid, _) = fixture(&tmp).await?;
    let inside = repo.join(".prometheon/worktrees/w1");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "prometheon/kept",
            inside.to_str().ok_or("path")?,
        ],
    )?;
    let purge = removed(&d, &pid).await?;
    assert_eq!(purge_records(&d, &purge).await?.0, StatusCode::NO_CONTENT);
    assert!(!git(&repo, &["worktree", "list"])?.contains(".prometheon"));
    git(&repo, &["branch", "-D", "prometheon/kept"])?;
    d.shutdown().await;
    Ok(())
}

/// The folder `repo` holds a leftover of a failed delete: its one `.prometheon-deleting-*`.
fn leftover(repo: &Path) -> TestResult<std::path::PathBuf> {
    let found = std::fs::read_dir(repo)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with(".prometheon-deleting-"))
        })
        .collect::<Vec<_>>();
    assert_eq!(found.len(), 1, "{found:?}");
    Ok(found.into_iter().next().ok_or("no leftover")?)
}

/// A delete that fails midway leaves no half store in place, says what is left (out of Git's
/// sight), keeps the project in Recently Deleted, and a retry finishes it with the ticked
/// branch; what was left stays where the 500 said.
#[cfg(unix)]
#[tokio::test]
async fn a_delete_that_fails_midway_keeps_the_project_and_a_retry_finishes() -> TestResult {
    use std::os::unix::fs::PermissionsExt as _;
    let tmp = TempDir::new()?;
    let (d, repo, pid, [sid, _]) = fixture(&tmp).await?;
    let name = session_branch_name(&SessionId::new(sid.as_str()));
    undelivered(&repo, &name, "b.txt")?;
    let stuck = repo.join(".prometheon/runs/stuck");
    std::fs::create_dir_all(&stuck)?;
    std::fs::write(stuck.join("f.txt"), "x")?;
    std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(0o555))?;
    let chosen = json!({"delete_branches": [{"folder": repo, "branch": name}]});
    let uri = format!("/api/projects/{pid}");
    assert_eq!(
        call(&d, Method::DELETE, &uri, chosen).await?.0,
        StatusCode::NO_CONTENT
    );
    let purge = format!("/api/retention/purge/project/{pid}");
    let (status, answer) = purge_records(&d, &purge).await?;
    let aside = leftover(&repo)?;
    let left = aside.join("runs/stuck");
    std::fs::set_permissions(&left, std::fs::Permissions::from_mode(0o755))?;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{answer}");
    let named = aside
        .file_name()
        .ok_or("name")?
        .to_string_lossy()
        .into_owned();
    assert!(
        answer["detail"].as_str().unwrap_or("").contains(&named),
        "{answer}"
    );
    assert!(!repo.join(".prometheon").exists() && left.is_dir());
    assert!(git(&repo, &["status", "--porcelain"])?.is_empty());
    assert_eq!(d.state().db.list_removed_workspaces().await?.len(), 1);
    assert!(!git(&repo, &["branch", "--list", &name])?.is_empty());
    assert_eq!(purge_records(&d, &purge).await?.0, StatusCode::NO_CONTENT);
    assert!(git(&repo, &["branch", "--list", &name])?.is_empty());
    assert!(left.is_dir() && repo.join("a.txt").is_file());
    assert!(d.state().db.list_removed_workspaces().await?.is_empty());
    d.shutdown().await;
    Ok(())
}

/// A folder merely named like the aside folder is the person's: it stays.
#[tokio::test]
async fn a_folder_named_like_the_aside_folder_is_never_deleted() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, repo, pid, _) = fixture(&tmp).await?;
    let theirs = repo.join(".prometheon-deleting");
    std::fs::create_dir_all(&theirs)?;
    std::fs::write(theirs.join("mine.txt"), "mine")?;
    let purge = removed(&d, &pid).await?;
    assert_eq!(purge_records(&d, &purge).await?.0, StatusCode::NO_CONTENT);
    assert!(theirs.join("mine.txt").is_file() && !repo.join(".prometheon").exists());
    d.shutdown().await;
    Ok(())
}

/// Review fix check B1: the same folder added again through the Data volume's own path is a
/// live project on the same records.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn the_same_folder_under_another_mount_path_is_another_projects() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, repo, pid, _) = fixture(&tmp).await?;
    let alias = Path::new("/System/Volumes/Data").join(repo.strip_prefix("/")?);
    if !alias.join("a.txt").is_file() {
        return Ok(());
    }
    let purge = removed(&d, &pid).await?;
    second_project(&d, &alias, "Same").await?;
    d.state().workspaces.evict(&alias).await;
    assert_eq!(
        refused(&purge_records(&d, &purge).await?),
        not_this_project()
    );
    assert!(repo.join(".prometheon/store.db").is_file());
    d.shutdown().await;
    Ok(())
}

/// Review fix check B1: the folder renamed by case, added again, renamed back.
#[tokio::test]
async fn the_same_folder_added_again_under_another_case_is_another_projects() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, repo, pid, _) = fixture(&tmp).await?;
    let purge = removed(&d, &pid).await?;
    let upper = repo.with_file_name("REPO");
    std::fs::rename(&repo, &upper)?;
    if repo.exists() != upper.exists() {
        return Ok(()); // a case-sensitive volume: two names, two folders
    }
    second_project(&d, &upper, "Upper").await?;
    d.state().workspaces.evict(&upper).await;
    std::fs::rename(&upper, &repo)?;
    assert_eq!(
        refused(&purge_records(&d, &purge).await?),
        not_this_project()
    );
    assert!(repo.join(".prometheon/store.db").is_file());
    d.shutdown().await;
    Ok(())
}

/// The exclude line stays while a forgotten project's kept records are in the repository.
#[tokio::test]
async fn the_exclude_line_stays_for_records_kept_in_the_repository() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, repo, pid, _) = fixture(&tmp).await?;
    let sub = second_project(&d, &repo.join("sub"), "Sub").await?;
    let purge = removed(&d, &pid).await?;
    assert_eq!(
        call(&d, Method::DELETE, &purge, Value::Null).await?.0,
        StatusCode::NO_CONTENT
    );
    let purge = removed(&d, &sub).await?;
    assert_eq!(purge_records(&d, &purge).await?.0, StatusCode::NO_CONTENT);
    let exclude = std::fs::read_to_string(repo.join(".git/info/exclude"))?;
    assert!(exclude.lines().any(|l| l == ".prometheon/"), "{exclude}");
    assert!(git(&repo, &["status", "--porcelain"])?.is_empty());
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn records_are_not_deleted_while_a_run_works_in_the_folder() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, repo, pid, _) = fixture(&tmp).await?;
    let purge = removed(&d, &pid).await?;
    let run = flow_contracts::RunId::from("run_busy");
    let (_store, guard) = d.state().workspaces.open_for_run(&repo, run).await?;
    let ask = json!({"delete_records": true});
    let (status, body) = call(&d, Method::DELETE, &purge, ask).await?;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["fields"][0]["code"], json!("project_has_active_run"));
    assert!(repo.join(".prometheon/store.db").is_file());
    assert_eq!(d.state().db.list_removed_workspaces().await?.len(), 1);
    drop(guard);
    d.shutdown().await;
    Ok(())
}

/// Kept records under a name Git quotes (`diseño/`) still keep the exclude line.
#[tokio::test]
async fn the_exclude_line_stays_for_kept_records_under_a_quoted_name() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, repo, pid, _) = fixture(&tmp).await?;
    let kept = second_project(&d, &repo.join("diseño"), "Diseño").await?;
    let purge = removed(&d, &kept).await?;
    assert_eq!(
        call(&d, Method::DELETE, &purge, Value::Null).await?.0,
        StatusCode::NO_CONTENT
    );
    assert!(repo.join("diseño/.prometheon/store.db").is_file());
    let purge = removed(&d, &pid).await?;
    assert_eq!(purge_records(&d, &purge).await?.0, StatusCode::NO_CONTENT);
    let exclude = std::fs::read_to_string(repo.join(".git/info/exclude"))?;
    assert!(exclude.lines().any(|l| l == ".prometheon/"), "{exclude}");
    assert!(git(&repo, &["status", "--porcelain"])?.is_empty());
    d.shutdown().await;
    Ok(())
}

/// A retry deletes a ticked branch of a second folder whose worktree was inside the records:
/// Git forgets that worktree first.
#[cfg(unix)]
#[tokio::test]
async fn a_retry_deletes_a_ticked_branch_whose_worktree_was_in_the_records() -> TestResult {
    use std::os::unix::fs::PermissionsExt as _;
    let tmp = TempDir::new()?;
    let (d, repo, pid, [sid, _]) = fixture(&tmp).await?;
    let second = repo.with_file_name("second");
    repo_at(&second)?;
    let folder = json!({"path": second, "label": "Second", "is_primary_output": false, "access": "ReadWrite", "description": ""});
    let uri = format!("/api/projects/{pid}/folders");
    let (status, body) = call(&d, Method::POST, &uri, folder).await?;
    assert!(status.is_success(), "{body}");
    let branch = session_branch_name(&SessionId::new(sid.as_str()));
    undelivered(&second, &branch, "b.txt")?;
    let inside = repo.join(".prometheon/worktrees/w2");
    git(
        &second,
        &[
            "worktree",
            "add",
            "-q",
            inside.to_str().ok_or("path")?,
            &branch,
        ],
    )?;
    let stuck = repo.join(".prometheon/runs/stuck");
    std::fs::create_dir_all(&stuck)?;
    std::fs::write(stuck.join("f.txt"), "x")?;
    std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(0o555))?;
    let chosen = json!({"delete_branches": [{"folder": second, "branch": branch}]});
    let uri = format!("/api/projects/{pid}");
    let (status, body) = call(&d, Method::DELETE, &uri, chosen).await?;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let purge = format!("/api/retention/purge/project/{pid}");
    assert_eq!(
        purge_records(&d, &purge).await?.0,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    let left = leftover(&repo)?.join("runs/stuck");
    std::fs::set_permissions(&left, std::fs::Permissions::from_mode(0o755))?;
    assert!(!git(&second, &["branch", "--list", &branch])?.is_empty());
    assert_eq!(purge_records(&d, &purge).await?.0, StatusCode::NO_CONTENT);
    assert!(git(&second, &["branch", "--list", &branch])?.is_empty());
    d.shutdown().await;
    Ok(())
}
