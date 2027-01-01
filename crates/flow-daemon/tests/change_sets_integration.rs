#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Change sets recorded by a session (CHANGES-04), over a fake Hermes in a temporary workspace:
//! a step that commits one file leaves one row with the session branch's commits before and
//! after and its masked diff in `.prometheon/sessions/<id>/changes/<change set id>.json`; a
//! repaired step leaves two rows whose second diff starts at the first row's base; a run that
//! moved nothing and a folder without Git leave none; the person's HEAD, index, working tree and
//! branches stay as they were, and nothing is written under the data folder. CHANGES-04B: the
//! session's GETs list the rows and serve one stored diff, and deleting the session removes them.

mod support;

use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    CardDiffResponse, ChangeSetId, ChangeSetRecord, ChangeSetsResponse, CliProviderDetector,
    DeliveryRecord, DiffLinesResponse, FlowConfigFile, FlowEngineBackend, HarnessDetection,
    HarnessId, LoginState, Session, SessionId, SessionStatus, WorkspacePaths,
};
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon_with_detector};
use flow_engine::{SECRET_REMOVED_MARK, TurnRoundFlowEngine};
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct FakeHermes(PathBuf);

#[async_trait]
impl CliProviderDetector for FakeHermes {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("Hermes"),
            version: Some("1.0.0-fake".to_owned()),
            checked_versions: None,
            checked_version_notice: None,
            installed: true,
            login: LoginState::SignedIn,
            resolved_path: Some(self.0.clone()),
        }]
    }
}

async fn send(d: &RunningDaemon, m: Method, uri: &str, body: Value) -> TestResult<Value> {
    let (status, body) = call(d, m, uri, body).await?;
    if !status.is_success() {
        return Err(format!("{uri}: {status} {body}").into());
    }
    Ok(body)
}

async fn call(
    d: &RunningDaemon,
    m: Method,
    uri: &str,
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let req = Request::builder()
        .method(m)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = d.router().oneshot(req).await?;
    let (status, bytes) = (resp.status(), to_bytes(resp.into_body(), 4 << 20).await?);
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

fn git(dir: &Path, args: &[&str]) -> TestResult<String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=T", "-c", "user.email=t@x.invalid"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::null())
        .output()?;
    if !out.status.success() {
        return Err(format!("git {args:?}: {out:?}").into());
    }
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

/// The key-shaped value of the masking tests: the first key shape of the shipped patterns.
fn key_value() -> TestResult<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../definitions/secret-patterns.json");
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    let shape = &doc["key_shapes"][0];
    let prefix = shape["prefix"].as_str().ok_or("no prefix")?;
    let len = usize::try_from(shape["min_length"].as_u64().ok_or("no min_length")?)?;
    let body: String = "a1B2c3D4e5".chars().cycle().take(len + 8).collect();
    Ok(format!("{prefix}{body}"))
}

/// What the person's repository shows: HEAD, the index, the working tree and their branches.
fn person_view(ws: &Path) -> TestResult<Vec<String>> {
    let branches = git(
        ws,
        &[
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            "refs/heads",
        ],
    )?;
    let own: Vec<&str> = (branches.lines())
        .filter(|l| !l.starts_with("refs/heads/prometheon/"))
        .collect();
    Ok(vec![
        git(ws, &["symbolic-ref", "HEAD"])?,
        git(ws, &["rev-parse", "HEAD"])?,
        git(ws, &["ls-files", "--stage"])?,
        git(ws, &["status", "--porcelain", "--untracked-files=all"])?,
        own.join("\n"),
    ])
}

/// `<root>/ws`, a Git repository with one commit on `main` when `with_git`.
fn workspace(root: &Path, with_git: bool) -> TestResult<PathBuf> {
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;
    if with_git {
        std::fs::write(ws.join("README.md"), "hello\n")?;
        git(&ws, &["init", "-q", "-b", "main"])?;
        git(&ws, &["add", "README.md"])?;
        git(&ws, &["commit", "-q", "-m", "base"])?;
    }
    Ok(ws)
}

/// Runs a session of one Text step in `ws` whose fake Hermes runs `body` (shell, in the node's
/// folder) to its end; answers the session and its change sets.
async fn run_session(
    root: &Path,
    ws: &Path,
    body: &str,
) -> TestResult<(Session, Vec<ChangeSetRecord>)> {
    let (d, s, rows) = start_session(root, ws, body).await?;
    d.shutdown().await;
    Ok((s, rows))
}

/// [`run_session`], answering the daemon too, still running.
async fn start_session(
    root: &Path,
    ws: &Path,
    body: &str,
) -> TestResult<(RunningDaemon, Session, Vec<ChangeSetRecord>)> {
    let cli = root.join("hermes");
    std::fs::write(&cli, format!("#!/bin/sh\n{body}\n"))?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d =
        start_daemon_with_detector(support::accepted(config), Arc::new(FakeHermes(cli))).await?;
    let outcome = async {
        let req = json!({"name": "P", "description": "", "root_path": ws});
        let project = send(&d, Method::POST, "/api/projects", req).await?;
        let tools = json!({"read": true, "edit": true, "shell": false, "web": false, "library_item_ids": []});
        let profile = json!({"project_id": null, "name": "Change worker", "role": "Worker", "avatar_cas_hash": null,
            "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null, "system_prompt": "", "main_prompt": "WORK", "tools": tools},
            "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null}, "ui_meta": null, "loop_guard": null});
        let agent = send(&d, Method::POST, "/api/agents", profile).await?;
        let flow: FlowConfigFile = serde_json::from_value(json!({
            "schema_version": 1, "flow_id": "flw_changes", "name": "changes", "description": "", "is_template": false, "engine_class": "TurnRoundFlowEngine",
            "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
            "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
            "turns": [{"id": "work", "order_index": 1, "title": "work", "description": "", "output_kind": "Text"}],
            "agents": [{"node_id": "n_work", "label": "n_work", "agent_id": agent["id"], "turn_id": "work", "output_kind": "Text", "position": {"x": 1, "y": 0}}],
            "inputs": [], "loops": [],
            "connections": [{"id": "c1", "from_node": "start", "from_port": "out", "to_node": "n_work", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}],
        }))?;
        let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
        send(&d, Method::POST, "/api/flows", graph).await?;
        let req = json!({"project_id": project["id"], "flow_id": "flw_changes", "title": "c", "brief": "Goal", "yolo_enabled": true, "turns": [], "delivery_policy": "Manual"});
        let sid = send(&d, Method::POST, "/api/sessions", req).await?["id"]
            .as_str()
            .ok_or("no session id")?
            .to_owned();
        let uri = format!("/api/sessions/{sid}");
        for _ in 0..600 {
            let s: Session = serde_json::from_value(send(&d, Method::GET, &uri, Value::Null).await?)?;
            if matches!(s.status, SessionStatus::Completed | SessionStatus::Failed) {
                let store = d.state().workspaces.open(ws).await?;
                let rows = store.db().list_change_sets(&SessionId::new(sid)).await?;
                return Ok::<_, Box<dyn std::error::Error>>((s, rows));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err("the session never ended".into())
    }
    .await;
    match outcome {
        Ok((s, rows)) => Ok((d, s, rows)),
        Err(err) => {
            d.shutdown().await;
            Err(err)
        }
    }
}

fn stored_diff(ws: &Path, row: &ChangeSetRecord) -> TestResult<(String, CardDiffResponse)> {
    let file = WorkspacePaths::of(ws).session_change_file(&row.session_id, &row.id);
    let text = std::fs::read_to_string(file.ok_or("no file path")?)?;
    let diff = serde_json::from_str(&text)?;
    Ok((text, diff))
}

/// Acceptance 1, 5 and 9: one step that commits one file holding a key leaves one row and its
/// masked diff; the person's repository is as it was and the data folder holds no change set.
#[tokio::test]
async fn a_step_that_commits_a_file_leaves_one_change_set_with_its_masked_diff() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (ws, key) = (workspace(&root, true)?, key_value()?);
    let body = format!("printf 'work\\nvalue {key}\\n' > out.txt\necho done");
    let before = person_view(&ws)?;
    let (s, rows) = run_session(&root, &ws, &body).await?;
    assert_eq!(s.status, SessionStatus::Completed, "{:?}", s.turns);
    let [row] = &rows[..] else {
        return Err(format!("one change set: {rows:?}").into());
    };
    assert!(
        row.branch.starts_with("prometheon/session-"),
        "{}",
        row.branch
    );
    assert_eq!(row.head_sha, git(&ws, &["rev-parse", &row.branch])?);
    assert_eq!(row.review_base_sha, row.base_sha);
    assert_eq!(row.base_sha, git(&ws, &["rev-parse", "main"])?);
    assert_eq!(
        row.node_ids
            .iter()
            .map(flow_contracts::NodeId::as_str)
            .collect::<Vec<_>>(),
        ["n_work"]
    );
    let paths: Vec<&str> = row.summary.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!((paths, row.summary.insertions), (vec!["out.txt"], 2));
    assert_eq!(row.secrets_removed, Some(1));
    let (text, diff) = stored_diff(&ws, row)?;
    assert!(!text.contains(&key), "the key never reaches the file");
    let lines: Vec<&str> = (diff.files.iter().flat_map(|f| f.hunks.iter().flatten()))
        .flat_map(|h| h.lines.iter().map(|l| l.text.as_str()))
        .collect();
    assert_eq!(lines, ["work", &format!("value {SECRET_REMOVED_MARK}")]);
    assert_eq!(
        (
            diff.from_saved_artifact,
            diff.base_sha == row.review_base_sha
        ),
        (true, true)
    );
    assert_eq!(person_view(&ws)?, before);
    // Nothing of the change set is under the data folder.
    let mut todo = vec![root.join("data")];
    while let Some(dir) = todo.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let path = entry?.path();
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
            let name = name.unwrap_or_default();
            assert!(
                name != "changes" && !name.contains(row.id.as_str()),
                "{}",
                path.display()
            );
            if path.is_dir() {
                todo.push(path);
            }
        }
    }
    Ok(())
}

/// A fake Hermes whose first answer fails its check (it writes `a.txt`) and whose repair writes
/// `b.txt`: two change sets of one step.
const REPAIR: &str = "case \"$*\" in *'Fix your last output'*) printf 'b\\n' > b.txt; echo done; exit 0 ;; esac\nprintf 'a\\n' > a.txt";

/// Acceptance 3 and 4: a step whose first answer fails its check and is repaired has two rows,
/// the second's diff starting at the first's base; a run that moved nothing and a folder
/// without Git leave none.
#[tokio::test]
async fn repairs_add_a_change_set_and_runs_without_changes_or_git_add_none() -> TestResult {
    // (fake CLI, a Git repository, change sets)
    let cases = [
        (REPAIR, true, 2),
        ("echo done", true, 0),
        ("printf 'x\\n' > out.txt\necho done", false, 0),
    ];
    for (body, with_git, count) in cases {
        let tmp = tempfile::TempDir::new()?;
        let root = std::fs::canonicalize(tmp.path())?;
        let ws = workspace(&root, with_git)?;
        let (s, rows) = run_session(&root, &ws, body).await?;
        assert_eq!(s.status, SessionStatus::Completed, "{body}: {:?}", s.turns);
        assert_eq!(rows.len(), count, "{body}: {rows:?}");
        if let [first, second] = &rows[..] {
            assert_eq!(second.base_sha, first.head_sha);
            assert_eq!(second.review_base_sha, first.base_sha);
            let (_, diff) = stored_diff(&ws, second)?;
            let files: Vec<&str> = diff.files.iter().map(|f| f.path.as_str()).collect();
            assert_eq!(
                (diff.base_sha.as_str(), files),
                (first.base_sha.as_str(), vec!["a.txt", "b.txt"])
            );
        }
    }
    Ok(())
}

/// Every path below `dir` but those below `skip`, sorted.
fn paths_below(dir: &Path, skip: &Path) -> TestResult<Vec<PathBuf>> {
    let (mut found, mut todo) = (Vec::new(), vec![dir.to_path_buf()]);
    while let Some(dir) = todo.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let path = entry?.path();
            if path.starts_with(skip) {
                continue;
            }
            if path.is_dir() {
                todo.push(path.clone());
            }
            found.push(path);
        }
    }
    found.sort();
    Ok(found)
}

async fn diff_answer(d: &RunningDaemon, s: &Session, id: &str) -> TestResult<(StatusCode, Value)> {
    let uri = format!("/api/sessions/{}/change-sets/{id}/diff", s.id);
    call(d, Method::GET, &uri, Value::Null).await
}

/// CHANGES-04B: the list (oldest first, narrowed, paged, with the delivery that brought each),
/// one stored diff, the 404s, and deleting the session.
#[tokio::test]
async fn a_session_reads_its_change_sets_and_deleting_it_removes_them() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = workspace(&root, true)?;
    let (d, s, rows) = start_session(&root, &ws, REPAIR).await?;
    let outcome = reads_then_delete(&d, &ws, &s, &rows).await;
    d.shutdown().await;
    outcome
}

async fn reads_then_delete(
    d: &RunningDaemon,
    ws: &Path,
    s: &Session,
    rows: &[ChangeSetRecord],
) -> TestResult {
    let [first, second] = rows else {
        return Err(format!("two change sets: {rows:?}").into());
    };
    let base = format!("/api/sessions/{}", s.id);
    let store = d.state().workspaces.open(ws).await?;
    // Acceptance 1: a delivery that lists the first change set.
    let delivery: DeliveryRecord = serde_json::from_value(json!({"delivery_id": "dlv_test",
        "repo": ws, "target_branch": "main", "previous_head": first.base_sha,
        "delivered_head": first.head_sha, "delivered_at_utc_ms": 1, "session_id": s.id,
        "folder_id": first.folder_id, "change_sets": [first.id]}))?;
    store.db().save_delivery(&delivery).await?;
    let all: ChangeSetsResponse = serde_json::from_value(
        send(d, Method::GET, &format!("{base}/change-sets"), Value::Null).await?,
    )?;
    let got: Vec<_> = (all.change_sets.iter())
        .map(|e| {
            (
                &e.record,
                e.delivery_id
                    .as_ref()
                    .map(flow_contracts::DeliveryId::as_str),
            )
        })
        .collect();
    assert_eq!(got, [(first, Some("dlv_test")), (second, None)]);
    let (turn, round) = (first.turn_id.as_str(), first.round);
    let both = vec![&first.id, &second.id];
    for (query, want) in [
        (format!("?turn_id={turn}"), both.clone()),
        ("?turn_id=trn_other".to_owned(), vec![]),
        (format!("?turn_id={turn}&round={round}"), both),
        (format!("?round={}", round + 1), vec![]),
        ("?limit=1".to_owned(), vec![&first.id]),
        ("?offset=1&limit=1".to_owned(), vec![&second.id]),
    ] {
        let uri = format!("{base}/change-sets{query}");
        let page = send(d, Method::GET, &uri, Value::Null).await?;
        let page: ChangeSetsResponse = serde_json::from_value(page)?;
        let ids: Vec<&ChangeSetId> = page.change_sets.iter().map(|e| &e.record.id).collect();
        assert_eq!(ids, want, "{query}");
    }
    // Acceptance 2: the stored diff, as stored.
    let (text, stored) = stored_diff(ws, second)?;
    let (status, served) = diff_answer(d, s, second.id.as_str()).await?;
    assert_eq!(status, StatusCode::OK, "{served}");
    assert_eq!(serde_json::from_value::<CardDiffResponse>(served)?, stored);
    assert!(stored.from_saved_artifact);
    // Acceptance 3: rows a path-like id or another session holds, each with a valid diff file
    // where a careless read would find it, answer as an unknown id does.
    let paths = WorkspacePaths::of(ws);
    let changes = paths.session_changes_dir(&s.id).ok_or("no folder")?;
    let other = SessionId::new("ses_other");
    for (id, session) in [
        ("a..b", &s.id),
        ("x\\y", &s.id),
        ("../evil", &s.id),
        ("chs_other", &other),
    ] {
        let head_sha = format!("{}{id}", first.head_sha);
        let row = ChangeSetRecord {
            id: ChangeSetId::new(id),
            session_id: session.clone(),
            head_sha,
            ..first.clone()
        };
        assert!(store.db().insert_change_set(&row).await?, "{id}");
        std::fs::write(changes.join(format!("{id}.json")), &text)?;
    }
    for (id, named) in [
        ("chs_none", "chs_none"),
        ("a..b", "a..b"),
        ("x%5Cy", "x\\y"),
        ("..%2Fevil", "../evil"),
        ("chs_other", "chs_other"),
    ] {
        let (status, body) = diff_answer(d, s, id).await?;
        assert_eq!(status, StatusCode::NOT_FOUND, "{id}: {body}");
        assert_eq!(
            body["detail"],
            format!("Change set '{named}' not found"),
            "{id}"
        );
    }
    // Acceptance 4: a file that is not JSON, too large, a link (to a valid copy) or removed.
    let file = paths
        .session_change_file(&s.id, &second.id)
        .ok_or("no path")?;
    let copy = changes.with_file_name("copy.json");
    std::fs::write(&copy, &text)?;
    let gone = format!(
        "The diff of this change is no longer kept. Its commits are on {}: {}..{}.",
        second.branch, second.review_base_sha, second.head_sha
    );
    for what in ["not JSON", "too large", "a link", "removed"] {
        match what {
            "not JSON" => std::fs::write(&file, "{not json")?,
            "too large" => std::fs::write(&file, format!("{text}{}", " ".repeat(2 << 20)))?,
            "a link" => {
                std::fs::remove_file(&file)?;
                std::os::unix::fs::symlink(&copy, &file)?;
            }
            _ => std::fs::remove_file(&file)?,
        }
        let (status, body) = diff_answer(d, s, second.id.as_str()).await?;
        assert_eq!(
            (status, &body["detail"]),
            (StatusCode::NOT_FOUND, &json!(gone)),
            "{what}"
        );
    }
    // Acceptance 6: the rows and the changes folder go, nothing else below `sessions`, and the
    // session branch stays.
    let kept = paths_below(&paths.sessions_dir(), &changes)?;
    assert!(changes.is_dir() && kept.contains(&copy));
    send(d, Method::DELETE, &base, Value::Null).await?;
    // The delete waits in Recently Deleted; its purge takes the changes.
    let purge = format!("/api/retention/purge/session/{}", s.id);
    send(d, Method::DELETE, &purge, Value::Null).await?;
    assert!(!changes.exists(), "{}", changes.display());
    assert_eq!(paths_below(&paths.sessions_dir(), &changes)?, kept);
    assert!(store.db().list_change_sets(&s.id).await?.is_empty());
    assert_eq!(store.db().list_change_sets(&other).await?.len(), 1);
    let branch = git(ws, &["rev-parse", &format!("refs/heads/{}", second.branch)])?;
    assert_eq!(branch, second.head_sha);
    Ok(())
}

/// The reviewer's whole-file view: a window of a change set's file at one of its two commits,
/// masked; a path outside the folder, a commit of no diff of it, a file it did not change, a
/// binary file and a link are each refused with one sentence, and the person's repository is
/// as it was.
#[tokio::test]
async fn a_change_set_serves_the_lines_of_its_files_with_path_safety() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (ws, key) = (workspace(&root, true)?, key_value()?);
    let body = format!(
        "printf 'one\\ntwo {key}\\nthree\\n' > notes.txt\nprintf 'a\\000b\\n' > blob.bin\nln -s ../../../etc/hosts out\nprintf 'hello\\nagain\\n' > README.md\necho done"
    );
    let before = person_view(&ws)?;
    let (d, s, rows) = start_session(&root, &ws, &body).await?;
    let outcome = async {
        let [row] = &rows[..] else {
            return Err(format!("one change set: {rows:?}").into());
        };
        let lines = |path: &str, commit: &str, start: u32| {
            let query = format!("path={path}&commit={commit}&start={start}&count=50");
            format!(
                "/api/sessions/{}/change-sets/{}/diff/lines?{query}",
                s.id, row.id
            )
        };
        let (head, base) = (row.head_sha.as_str(), row.review_base_sha.as_str());
        let read: DiffLinesResponse = serde_json::from_value(
            send(&d, Method::POST, &lines("notes.txt", head, 1), Value::Null).await?,
        )?;
        let got: Vec<(&str, Option<u32>)> = (read.lines.iter())
            .map(|l| (l.text.as_str(), l.new_line))
            .collect();
        let masked = format!("two {SECRET_REMOVED_MARK}");
        assert_eq!(
            got,
            [
                ("one", Some(1)),
                (masked.as_str(), Some(2)),
                ("three", Some(3))
            ]
        );
        let old: DiffLinesResponse = serde_json::from_value(
            send(&d, Method::POST, &lines("README.md", base, 1), Value::Null).await?,
        )?;
        assert_eq!(
            old.lines
                .iter()
                .map(|l| l.text.as_str())
                .collect::<Vec<_>>(),
            ["hello"]
        );
        let listed: Vec<&str> = row.summary.files.iter().map(|f| f.path.as_str()).collect();
        let mut cases = vec![
            (
                lines("../ws/README.md", head, 1),
                StatusCode::UNPROCESSABLE_ENTITY,
                "not a path inside",
            ),
            (
                lines("notes.txt", head, 0),
                StatusCode::UNPROCESSABLE_ENTITY,
                "counted from 1",
            ),
            (
                lines("notes.txt", &"0".repeat(40), 1),
                StatusCode::CONFLICT,
                "starts or ends",
            ),
            (
                lines("other.txt", head, 1),
                StatusCode::NOT_FOUND,
                "not a file of this change",
            ),
            (
                lines("notes.txt", base, 1),
                StatusCode::NOT_FOUND,
                "does not exist at that commit",
            ),
            (
                lines("blob.bin", head, 1),
                StatusCode::CONFLICT,
                "binary file",
            ),
        ];
        if listed.contains(&"out") {
            cases.push((lines("out", head, 1), StatusCode::CONFLICT, "is a link"));
        }
        let uri = format!(
            "/api/sessions/{}/change-sets/..%2Fx/diff/lines?path=a&commit={head}&start=1",
            s.id
        );
        cases.push((uri, StatusCode::NOT_FOUND, "not found"));
        for (uri, status, needle) in cases {
            let (got, body) = call(&d, Method::POST, &uri, Value::Null).await?;
            assert_eq!(got, status, "{uri}: {body}");
            let text = body.to_string();
            assert!(text.contains(needle), "{uri}: {text}");
            assert!(
                !text.contains(&root.display().to_string()),
                "{uri} leaked a path: {text}"
            );
        }
        assert_eq!(person_view(&ws)?, before);
        Ok::<_, Box<dyn std::error::Error>>(())
    }
    .await;
    d.shutdown().await;
    outcome
}
