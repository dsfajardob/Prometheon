#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! "Try an example" (W8-EXAMPLES §5.5): the embedded list, a preview that writes nothing, a
//! copy that makes the repository and the project, every refusal before anything is written,
//! the person's hooks and signing kept out of the example's commits, and `missing_apps` worked
//! out by looking only. It names only `calculator-tdd` of the shipped examples and the
//! test-only fixture `fixture-two-commits` (`tests/fixtures/examples/`), which a test switches
//! in with `set_example_fixtures_for_tests`.

mod support;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
    time::SystemTime,
};

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    CopyExampleResponse, ExampleSummary, ExamplesResponse, LinkedFolder, Project,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon,
    examples::{set_example_env_for_tests, set_example_fixtures_for_tests},
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const FIXTURE: &str = "fixture-two-commits";
const FIXTURE_ENV: &str = "PROMETHEON_FIXTURE_APP";

async fn boot(tmp: &TempDir, git_config: Option<PathBuf>) -> TestResult<(RunningDaemon, Router)> {
    let daemon = support::start_daemon_without_clis(support::accepted(DaemonConfig {
        data_dir: tmp.path().join("data"),
        port: 0,
        git_config_global: git_config,
        ..DaemonConfig::default()
    }))
    .await?;
    let router = daemon.router();
    Ok((daemon, router))
}

async fn send(
    daemon: &RunningDaemon,
    router: &Router,
    method: Method,
    uri: &str,
    body: Option<&Value>,
) -> TestResult<(StatusCode, Vec<u8>)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))?;
    let resp = router.clone().oneshot(req).await?;
    let status = resp.status();
    Ok((status, to_bytes(resp.into_body(), 1 << 22).await?.to_vec()))
}

async fn list(daemon: &RunningDaemon, router: &Router) -> TestResult<Vec<ExampleSummary>> {
    let (st, bytes) = send(daemon, router, Method::GET, "/api/examples", None).await?;
    assert_eq!(st, StatusCode::OK, "{}", String::from_utf8_lossy(&bytes));
    Ok(serde_json::from_slice::<ExamplesResponse>(&bytes)?.examples)
}

async fn copy(
    daemon: &RunningDaemon,
    router: &Router,
    id: &str,
    body: &Value,
) -> TestResult<(StatusCode, Vec<u8>)> {
    send(
        daemon,
        router,
        Method::POST,
        &format!("/api/examples/{id}/copy"),
        Some(body),
    )
    .await
}

/// Every path under `root` with its kind, size and time: equal before and after means nothing
/// was written.
fn snapshot(root: &Path) -> TestResult<BTreeMap<PathBuf, (bool, u64, SystemTime)>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(path) = stack.pop() {
        let meta = std::fs::symlink_metadata(&path)?;
        out.insert(path.clone(), (meta.is_dir(), meta.len(), meta.modified()?));
        if meta.is_dir() {
            for entry in std::fs::read_dir(&path)? {
                stack.push(entry?.path());
            }
        }
    }
    Ok(out)
}

fn git(dir: &Path, args: &[&str]) -> TestResult<String> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output()?;
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

fn field_code(bytes: &[u8]) -> String {
    serde_json::from_slice::<Value>(bytes)
        .ok()
        .and_then(|v| v["fields"][0]["code"].as_str().map(str::to_owned))
        .unwrap_or_default()
}

#[tokio::test]
async fn the_list_is_sorted_and_every_example_runs_a_shipped_template() -> TestResult {
    let tmp = TempDir::new()?;
    let (daemon, api) = boot(&tmp, support::test_git_config()).await?;
    let examples = list(&daemon, &api).await?;
    let keys: Vec<(u32, &str)> = examples
        .iter()
        .map(|e| (e.sort_index, e.id.as_str()))
        .collect();
    let mut sorted = keys.clone();
    sorted.sort_unstable();
    assert_eq!(keys, sorted, "sorted by sort_index, then id");

    let (st, bytes) = send(&daemon, &api, Method::GET, "/api/flow-templates", None).await?;
    assert_eq!(st, StatusCode::OK);
    let shipped: Vec<String> = serde_json::from_slice::<Vec<Value>>(&bytes)?
        .iter()
        .filter_map(|t| t["id"].as_str().map(str::to_owned))
        .collect();
    for example in &examples {
        assert!(
            shipped.contains(&example.flow_id.to_string()),
            "{} runs {}",
            example.id,
            example.flow_id
        );
        assert!(
            example.commit_count >= 1 && example.file_count >= 1,
            "{}",
            example.id
        );
    }
    let calc = examples
        .iter()
        .find(|e| e.id == "calculator-tdd")
        .ok_or("no calculator-tdd")?;
    assert_eq!((calc.file_count, calc.commit_count), (4, 1));
    assert!(calc.needs_apps.is_empty() && calc.missing_apps.is_empty());
    assert!(!calc.brief.is_empty() && !calc.needs_clis.is_empty());
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_preview_writes_nothing_and_a_copy_makes_the_repository_and_the_project() -> TestResult {
    let tmp = TempDir::new()?;
    let (daemon, api) = boot(&tmp, support::test_git_config()).await?;
    let parent = tmp.path().join("examples");
    std::fs::create_dir_all(&parent)?;
    let parent = std::fs::canonicalize(&parent)?;
    let before = snapshot(&parent)?;

    let (st, bytes) = copy(
        &daemon,
        &api,
        "calculator-tdd",
        &json!({ "parent_path": parent }),
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "{}", String::from_utf8_lossy(&bytes));
    let preview: CopyExampleResponse = serde_json::from_slice(&bytes)?;
    let target = parent.join("calculator-tdd");
    assert!(!preview.written && preview.project.is_none());
    assert_eq!(PathBuf::from(&preview.root_path), target);
    assert_eq!((preview.files.len(), preview.commit_count), (4, 1));
    assert_eq!(snapshot(&parent)?, before, "a preview writes nothing");

    let (st, bytes) = copy(
        &daemon,
        &api,
        "calculator-tdd",
        &json!({ "parent_path": parent, "confirm": true }),
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "{}", String::from_utf8_lossy(&bytes));
    let done: CopyExampleResponse = serde_json::from_slice(&bytes)?;
    assert!(done.written);
    assert_eq!(done.files, preview.files);
    assert_eq!(done.flow_id.to_string(), "tpl_calculator_tdd");
    let project = done.project.ok_or("no project")?;
    assert_eq!(project.root_path, target);
    for file in &done.files {
        assert!(target.join(file).is_file(), "{file}");
    }
    assert_eq!(git(&target, &["log", "--format=%s"])?, "Start");
    assert_eq!(
        git(&target, &["rev-parse", "--abbrev-ref", "HEAD"])?,
        "main"
    );
    assert_eq!(
        git(&target, &["status", "--porcelain"])?,
        "",
        "the project's own folder stays out of Git"
    );
    assert_eq!(
        git(&target, &["log", "--format=%an"])?,
        "Prometheon Test",
        "the person's own identity"
    );
    let (_, bytes) = send(&daemon, &api, Method::GET, "/api/projects", None).await?;
    let projects: Vec<Project> = serde_json::from_slice(&bytes)?;
    assert!(
        projects.iter().any(|p| p.id == project.id),
        "registered as a project"
    );

    // A second copy into the same folder (the project's now) is refused, the first left as it was.
    let kept = snapshot(&target)?;
    let (st, bytes) = copy(
        &daemon,
        &api,
        "calculator-tdd",
        &json!({ "parent_path": parent, "confirm": true }),
    )
    .await?;
    assert_eq!(
        st,
        StatusCode::CONFLICT,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    assert_eq!(field_code(&bytes), "already_a_project");
    assert_eq!(snapshot(&target)?, kept);
    assert_eq!(git(&target, &["log", "--format=%s"])?, "Start");
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn an_example_with_history_gets_its_commits_in_order_and_its_check_command() -> TestResult {
    set_example_fixtures_for_tests(true);
    let tmp = TempDir::new()?;
    let (daemon, api) = boot(&tmp, support::test_git_config()).await?;
    let parent = std::fs::canonicalize(tmp.path())?;
    let body = json!({ "parent_path": parent, "folder_name": "My fixture", "confirm": true });
    let (st, bytes) = copy(&daemon, &api, FIXTURE, &body).await?;
    assert_eq!(st, StatusCode::OK, "{}", String::from_utf8_lossy(&bytes));
    let done: CopyExampleResponse = serde_json::from_slice(&bytes)?;
    let target = parent.join("My fixture");
    assert_eq!(done.files, [".gitignore", "README.md", "docs/notes.md"]);
    assert_eq!(done.commit_count, 2);
    assert_eq!(
        git(&target, &["log", "--format=%s"])?,
        "feat: a second commit\nStart"
    );
    assert_eq!(
        git(&target, &["log", "-1", "--format=%b"])?,
        "Its body line."
    );
    assert_eq!(
        git(&target, &["show", "--name-only", "--format=", "HEAD"])?,
        "README.md\ndocs/notes.md"
    );
    assert!(
        std::fs::read_to_string(target.join("README.md"))?.contains("changed by its second commit")
    );

    let project = done.project.ok_or("no project")?;
    let declared = Some("python3 -m unittest -q".to_owned());
    assert_eq!(
        project
            .linked_folders
            .first()
            .and_then(|f| f.check_command.clone()),
        declared
    );
    let (_, bytes) = send(
        &daemon,
        &api,
        Method::GET,
        &format!("/api/projects/{}/folders", project.id),
        None,
    )
    .await?;
    let folders: Vec<LinkedFolder> = serde_json::from_slice(&bytes)?;
    let primary = folders
        .iter()
        .find(|f| f.is_primary_output)
        .ok_or("no primary folder")?;
    assert_eq!(
        primary.check_command, declared,
        "stored on the project's folder"
    );
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn with_no_git_identity_the_commits_use_the_app_fallback() -> TestResult {
    // No identity at all, an e-mail without a name, and an empty name: each is no identity,
    // and the commits get both fallback values, never a mix with the person's.
    for (i, config) in [
        "",
        "[user]\n\temail = person@example.com\n",
        "[user]\n\tname =\n\temail = person@example.com\n",
    ]
    .into_iter()
    .enumerate()
    {
        let tmp = TempDir::new()?;
        let sandbox = tmp.path().join("git-home");
        std::fs::create_dir_all(&sandbox)?;
        std::fs::write(sandbox.join(".gitconfig"), config)?;
        let (daemon, api) = boot(&tmp, Some(sandbox.join(".gitconfig"))).await?;
        let parent = std::fs::canonicalize(tmp.path())?;
        let (st, bytes) = copy(
            &daemon,
            &api,
            "calculator-tdd",
            &json!({ "parent_path": parent, "confirm": true }),
        )
        .await?;
        assert_eq!(
            st,
            StatusCode::OK,
            "{i}: {}",
            String::from_utf8_lossy(&bytes)
        );
        let target = parent.join("calculator-tdd");
        assert_eq!(
            git(&target, &["log", "--format=%an <%ae> / %cn <%ce>"])?,
            "Prometheon <prometheon@local> / Prometheon <prometheon@local>",
            "config {i}"
        );
        assert_eq!(
            std::fs::read_to_string(sandbox.join(".gitconfig"))?,
            config,
            "no Git config written"
        );
        daemon.shutdown().await;
    }
    Ok(())
}

#[tokio::test]
async fn the_persons_hooks_and_signing_stay_out_of_the_examples_commits() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (hooks, marker) = (root.join("hooks"), root.join("hook-ran"));
    std::fs::create_dir_all(&hooks)?;
    for hook in ["pre-commit", "commit-msg", "post-commit"] {
        let script = hooks.join(hook);
        std::fs::write(
            &script,
            format!("#!/bin/sh\necho {hook} >> '{}'\nexit 1\n", marker.display()),
        )?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))?;
        }
    }
    let config = root.join("gitconfig");
    std::fs::write(
        &config,
        format!(
            "[user]\n\tname = Example Person\n\temail = person@example.com\n\
             [core]\n\thooksPath = {}\n\
             [commit]\n\tgpgsign = true\n\
             [gpg]\n\tprogram = {}\n",
            hooks.display(),
            root.join("no-such-gpg").display()
        ),
    )?;
    let (daemon, api) = boot(&tmp, Some(config)).await?;
    let parent = root.join("parent");
    std::fs::create_dir_all(&parent)?;
    set_example_fixtures_for_tests(true);
    let (st, bytes) = copy(
        &daemon,
        &api,
        FIXTURE,
        &json!({ "parent_path": parent, "confirm": true }),
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "{}", String::from_utf8_lossy(&bytes));
    let target = parent.join(FIXTURE);
    assert_eq!(
        git(&target, &["log", "--format=%s %ae %G?"])?,
        "feat: a second commit person@example.com N\nStart person@example.com N",
        "the person's identity, unsigned"
    );
    assert!(!marker.exists(), "no hook of the person ran");
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn each_refusal_comes_before_anything_is_written() -> TestResult {
    let tmp = TempDir::new()?;
    let (daemon, api) = boot(&tmp, support::test_git_config()).await?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (parent, taken, a_file, repo) = (
        root.join("parent"),
        root.join("parent/taken"),
        root.join("a-file"),
        root.join("repo"),
    );
    std::fs::create_dir_all(&taken)?;
    std::fs::write(taken.join("mine.txt"), "the person's own file")?;
    std::fs::write(&a_file, "x")?;
    std::fs::create_dir_all(repo.join("inside"))?;
    git(&repo, &["init", "-q"])?;
    let before = snapshot(&root)?;

    let (st, _) = copy(
        &daemon,
        &api,
        "no-such-example",
        &json!({ "parent_path": parent, "confirm": true }),
    )
    .await?;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let cases = [
        (
            json!({ "parent_path": "relative/folder" }),
            StatusCode::UNPROCESSABLE_ENTITY,
            "not_absolute",
        ),
        (
            json!({ "parent_path": root.join("missing") }),
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_directory",
        ),
        (
            json!({ "parent_path": a_file }),
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_directory",
        ),
        (
            json!({ "parent_path": parent, "folder_name": "../escape" }),
            StatusCode::UNPROCESSABLE_ENTITY,
            "unsafe_folder_name",
        ),
        (
            json!({ "parent_path": parent, "folder_name": "a/b" }),
            StatusCode::UNPROCESSABLE_ENTITY,
            "unsafe_folder_name",
        ),
        (
            json!({ "parent_path": parent, "folder_name": "taken" }),
            StatusCode::CONFLICT,
            "folder_not_empty",
        ),
        (
            json!({ "parent_path": parent, "folder_name": ".git" }),
            StatusCode::UNPROCESSABLE_ENTITY,
            "dot_folder_name",
        ),
        (
            json!({ "parent_path": parent, "folder_name": ".Prometheon" }),
            StatusCode::UNPROCESSABLE_ENTITY,
            "dot_folder_name",
        ),
        (
            json!({ "parent_path": parent, "folder_name": ".hidden" }),
            StatusCode::UNPROCESSABLE_ENTITY,
            "dot_folder_name",
        ),
        (
            json!({ "parent_path": repo.join("inside") }),
            StatusCode::UNPROCESSABLE_ENTITY,
            "inside_git_repository",
        ),
    ];
    for (mut body, status, code) in cases {
        for confirm in [false, true] {
            body["confirm"] = json!(confirm);
            let (st, bytes) = copy(&daemon, &api, "calculator-tdd", &body).await?;
            assert_eq!(st, status, "{body}: {}", String::from_utf8_lossy(&bytes));
            assert_eq!(field_code(&bytes), code, "{body}");
            if code == "inside_git_repository" {
                let said = String::from_utf8_lossy(&bytes).into_owned();
                assert!(
                    said.contains(&format!("'{}'", repo.display())),
                    "names the repository's top folder: {said}"
                );
            }
        }
    }
    assert_eq!(snapshot(&root)?, before, "no refusal wrote anything");
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_folder_that_is_still_a_project_is_refused_before_anything_is_written() -> TestResult {
    let tmp = TempDir::new()?;
    let (daemon, api) = boot(&tmp, support::test_git_config()).await?;
    let parent = tmp.path().join("parent");
    std::fs::create_dir_all(&parent)?;
    let parent = std::fs::canonicalize(&parent)?;
    let body = json!({ "parent_path": parent, "confirm": true });
    let (st, bytes) = copy(&daemon, &api, "calculator-tdd", &body).await?;
    assert_eq!(st, StatusCode::OK, "{}", String::from_utf8_lossy(&bytes));

    // The person deletes the folder by hand, the project stays registered, and tries again.
    std::fs::remove_dir_all(parent.join("calculator-tdd"))?;
    let before = snapshot(&parent)?;
    for confirm in [false, true] {
        let body = json!({ "parent_path": parent, "confirm": confirm });
        let (st, bytes) = copy(&daemon, &api, "calculator-tdd", &body).await?;
        assert_eq!(
            st,
            StatusCode::CONFLICT,
            "{}",
            String::from_utf8_lossy(&bytes)
        );
        assert_eq!(field_code(&bytes), "already_a_project");
        assert!(String::from_utf8_lossy(&bytes).contains("Calculator"));
    }
    assert_eq!(snapshot(&parent)?, before, "nothing written");

    // Another name is a new folder and a new project.
    let body = json!({ "parent_path": parent, "folder_name": "again", "confirm": true });
    let (st, bytes) = copy(&daemon, &api, "calculator-tdd", &body).await?;
    assert_eq!(st, StatusCode::OK, "{}", String::from_utf8_lossy(&bytes));
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn missing_apps_is_found_by_looking_only() -> TestResult {
    set_example_fixtures_for_tests(true);
    let tmp = TempDir::new()?;
    let (daemon, api) = boot(&tmp, support::test_git_config()).await?;
    let fixture = |examples: &[ExampleSummary]| examples.iter().find(|e| e.id == FIXTURE).cloned();

    set_example_env_for_tests(FIXTURE_ENV, Some(tmp.path().join("not-there").as_os_str()));
    let missing = fixture(&list(&daemon, &api).await?).ok_or("no fixture")?;
    assert_eq!(missing.needs_apps, ["Fixture app"]);
    let names = |e: &ExampleSummary| {
        e.missing_apps
            .iter()
            .map(|a| a.name.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        names(&missing),
        ["Fixture app"],
        "a set variable naming no file is not found"
    );
    assert_eq!(
        missing.missing_apps[0].env.as_deref(),
        Some(FIXTURE_ENV),
        "the variable that can say where it is"
    );

    // A program that would leave a mark if anything started it.
    let marker = tmp.path().join("started");
    let app = tmp.path().join("fixture-app");
    std::fs::write(&app, format!("#!/bin/sh\ntouch '{}'\n", marker.display()))?;
    set_example_env_for_tests(FIXTURE_ENV, Some(app.as_os_str()));
    let found = fixture(&list(&daemon, &api).await?).ok_or("no fixture")?;
    assert!(found.missing_apps.is_empty(), "{:?}", found.missing_apps);
    assert!(!marker.exists(), "looking never starts the program");

    set_example_env_for_tests(FIXTURE_ENV, None);
    let unset = fixture(&list(&daemon, &api).await?).ok_or("no fixture")?;
    assert_eq!(
        names(&unset),
        ["Fixture app"],
        "nowhere on PATH or in its usual place"
    );
    daemon.shutdown().await;
    Ok(())
}
