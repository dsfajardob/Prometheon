#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Decision 9: "Open pull request" of a delivery through the person's own `gh`, and "Open in
//! editor". Each case runs again in a child process whose `PATH` holds only a fake `gh` (a
//! script, never the real one) and `git`, with `FLOW_DISABLE_OS_OPEN=1` and the case's
//! `EDITOR`: nothing opens, and the answer says what would have.

mod support;

use std::{path::Path, process::Stdio};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{DeliveryId, DeliveryRecord, SessionId};
use flow_daemon::{DaemonConfig, RunningDaemon, WorkspaceLookup};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const CHILD: &str = "PROMETHEON_TEST_TOOLS_CHILD";
const BIN: &str = "PROMETHEON_TEST_TOOLS_BIN";

/// A fake `gh`: `auth status` answers as `mode` says, `pr create` keeps its arguments, standard
/// input and prompt setting next to it, then prints an address or refuses. Shell built-ins only:
/// its `PATH` has nothing else.
const FAKE_GH: &str = r#"#!/bin/sh
dir=${0%/*}
read -r mode < "$dir/mode"
if [ "$1" = "auth" ]; then
  if [ "$mode" = "signed-out" ]; then echo "You are not logged into any GitHub hosts." >&2; exit 1; fi
  exit 0
fi
printf '%s\n' "$@" > "$dir/args"
for arg in "$@"; do case "$arg" in --head=*) head=${arg#--head=} ;; --base=*) base=${arg#--base=} ;; esac; done
if [ -z "$base" ] || [ "$head" = "$base" ]; then
  echo "pull request create failed: GraphQL: No commits between ${base:-main} and $head" >&2
  exit 1
fi
printf '%s\n' "$GH_PROMPT_DISABLED" > "$dir/prompt"
while IFS= read -r line || [ -n "$line" ]; do printf '%s\n' "$line"; done > "$dir/body"
if [ "$mode" = "refuse" ]; then
  echo "pull request create failed: GraphQL: No commits between trunk and main (createPullRequest)" >&2
  exit 1
fi
echo "Creating pull request for main into trunk in o/r"
echo "https://github.com/o/r/pull/7"
"#;

/// Whether this is the child process a test started.
fn in_child() -> bool {
    std::env::var_os(CHILD).is_some()
}

/// Runs the test `name` again in a child process with only `bin` on `PATH`, `EDITOR` set to
/// `editor` and opening turned off, and checks that it passed.
fn run_child(name: &str, bin: &Path, editor: &str) -> TestResult {
    let out = std::process::Command::new(std::env::current_exe()?)
        .args(["--exact", name])
        .env(CHILD, "1")
        .env(BIN, bin)
        .env("PATH", bin)
        .env("EDITOR", editor)
        .env_remove("VISUAL")
        .env("FLOW_DISABLE_OS_OPEN", "1")
        .stdin(Stdio::null())
        .output()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && text.contains("1 passed"),
        "{text}\n{err}"
    );
    Ok(())
}

/// A folder holding `git` (a link to the one on `PATH`) and, when asked, the fake `gh`.
#[cfg(unix)]
fn fake_bin(root: &Path, gh: bool) -> TestResult<std::path::PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin)?;
    let path = std::env::var_os("PATH").ok_or("no PATH")?;
    let git = (std::env::split_paths(&path))
        .map(|dir| dir.join("git"))
        .find(|candidate| candidate.is_file())
        .ok_or("no git on PATH")?;
    std::os::unix::fs::symlink(git, bin.join("git"))?;
    if gh {
        std::fs::write(bin.join("gh"), FAKE_GH)?;
        std::fs::set_permissions(bin.join("gh"), std::fs::Permissions::from_mode(0o755))?;
        std::fs::write(bin.join("mode"), "ok\n")?;
    }
    std::fs::write(bin.join("code"), "#!/bin/sh\nexit 0\n")?;
    std::fs::set_permissions(bin.join("code"), std::fs::Permissions::from_mode(0o755))?;
    Ok(bin)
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

/// A daemon over the repository `ws` (on `main`), its project and a session "Add login".
async fn session_daemon(root: &Path) -> TestResult<(RunningDaemon, Value, SessionId)> {
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;
    git(&ws, &["init", "-q", "-b", "main"])?;
    std::fs::write(ws.join("README.md"), "# Repo\n")?;
    git(&ws, &["add", "-A"])?;
    git(&ws, &["commit", "-qm", "init"])?;
    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = support::start_daemon_without_clis(support::accepted(config)).await?;
    let body = json!({ "name": "Shop", "description": "", "root_path": ws });
    let (status, project) = send(&d, Method::POST, "/api/projects", body).await?;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let body = json!({ "project_id": project["id"], "title": "Add login", "brief": "B",
        "yolo_enabled": false, "turns": [] });
    let (status, session) = send(&d, Method::POST, "/api/sessions", body).await?;
    assert_eq!(status, StatusCode::CREATED, "{session}");
    let sid = SessionId::new(session["id"].as_str().ok_or("no session")?);
    Ok((d, project, sid))
}

#[cfg(unix)]
#[tokio::test]
async fn a_pull_request_goes_through_the_persons_own_gh_and_says_what_came_of_it() -> TestResult {
    if !in_child() {
        let tmp = TempDir::new()?;
        let name = "a_pull_request_goes_through_the_persons_own_gh_and_says_what_came_of_it";
        return run_child(name, &fake_bin(tmp.path(), true)?, "vim");
    }
    let bin = std::path::PathBuf::from(std::env::var_os(BIN).ok_or("no bin")?);
    let root = TempDir::new()?;
    let (d, project, sid) = session_daemon(root.path()).await?;
    let ws = root.path().join("ws");
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(&ws).await? else {
        return Err("workspace not open".into());
    };
    let folder_id = project["linked_folders"][0]["id"]
        .as_str()
        .map(str::to_owned);
    let deliver = async |id: &str, branch: &str| -> TestResult<String> {
        let head = git(&ws, &["rev-parse", branch])?;
        let record = DeliveryRecord {
            delivery_id: DeliveryId::new(id),
            repo: ws.clone(),
            target_branch: branch.to_owned(),
            previous_head: head.clone(),
            delivered_head: head,
            delivered_at_utc_ms: 1,
            session_id: Some(sid.clone()),
            folder_id: folder_id.clone(),
            cards: None,
            change_sets: None,
            identity_source: None,
            taken_back: None,
        };
        store.db().save_delivery(&record).await?;
        Ok(format!("/api/sessions/{sid}/deliveries/{id}/pull-request"))
    };
    let unavailable = async |uri: &str, words: &str| -> TestResult {
        let (status, answer) = send(&d, Method::POST, uri, Value::Null).await?;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["outcome"], "unavailable", "{answer}");
        let reason = answer["reason"].as_str().unwrap_or_default();
        assert!(reason.contains(words), "{words}: {reason}");
        Ok(())
    };
    // A remote whose default branch is main; the delivered branch `feature` is not pushed yet.
    git(
        root.path(),
        &["init", "-q", "--bare", "-b", "main", "origin.git"],
    )?;
    let origin = root.path().join("origin.git").display().to_string();
    git(&ws, &["remote", "add", "origin", &origin])?;
    git(&ws, &["push", "-q", "-u", "origin", "main"])?;
    git(&ws, &["switch", "-q", "-c", "feature"])?;
    std::fs::write(ws.join("login.txt"), "login\n")?;
    git(&ws, &["add", "-A"])?;
    git(&ws, &["commit", "-qm", "Add login"])?;
    git(&ws, &["switch", "-q", "main"])?;
    let straight = deliver("dlv_main", "main").await?;
    unavailable(&straight, "Delivered straight to main").await?;
    let uri = deliver("dlv_pr", "feature").await?;
    unavailable(&uri, "Push feature first").await?;
    assert!(
        !bin.join("args").exists(),
        "gh is not asked before Git says it can be"
    );
    git(&ws, &["push", "-q", "-u", "origin", "feature"])?;

    // gh opens it: the address comes back; the title and branch only ever follow `=`, the
    // description goes on standard input, and gh asks nothing.
    let (status, answer) = send(&d, Method::POST, &uri, Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let opened = json!({"outcome": "opened", "url": "https://github.com/o/r/pull/7"});
    assert_eq!(answer, opened);
    let args = std::fs::read_to_string(bin.join("args"))?;
    assert_eq!(
        args,
        "pr\ncreate\n--title=Add login\n--body-file=-\n--head=feature\n--base=main\n"
    );
    assert_eq!(std::fs::read_to_string(bin.join("prompt"))?, "1\n");
    let body = std::fs::read_to_string(bin.join("body"))?;
    assert!(
        body.contains("Delivered by Prometheon into `feature`."),
        "{body}"
    );

    // gh refuses: its own words.
    std::fs::write(bin.join("mode"), "refuse\n")?;
    let (status, answer) = send(&d, Method::POST, &uri, Value::Null).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer["outcome"], "failed", "{answer}");
    let reason = answer["reason"].as_str().unwrap_or_default();
    assert!(
        reason.contains("No commits between trunk and main"),
        "{reason}"
    );
    std::fs::write(bin.join("mode"), "ok\n")?;

    // Work delivered after the last push is not proposed until it is pushed.
    git(&ws, &["switch", "-q", "feature"])?;
    std::fs::write(ws.join("login.txt"), "login 2\n")?;
    git(&ws, &["commit", "-qam", "More login"])?;
    git(&ws, &["switch", "-q", "main"])?;
    let later = deliver("dlv_later", "feature").await?;
    unavailable(&later, "does not have the delivered work").await?;

    // gh is not signed in, or not installed: the action is not offered, and says why.
    std::fs::write(bin.join("mode"), "signed-out\n")?;
    let (_, answer) = send(&d, Method::POST, &uri, Value::Null).await?;
    assert_eq!(answer["outcome"], "unavailable", "{answer}");
    assert!(
        answer["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("gh auth login")
    );
    std::fs::remove_file(bin.join("gh"))?;
    let (_, answer) = send(&d, Method::POST, &uri, Value::Null).await?;
    assert_eq!(answer["outcome"], "unavailable", "{answer}");
    assert!(
        answer["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("not installed")
    );

    // A delivery the session does not have.
    let other = format!("/api/sessions/{sid}/deliveries/dlv_none/pull-request");
    let (status, _) = send(&d, Method::POST, &other, Value::Null).await?;
    assert_eq!(status, StatusCode::NOT_FOUND);
    d.shutdown().await;
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn open_in_editor_uses_a_windowed_editor_and_only_inside_the_session_folder() -> TestResult {
    if !in_child() {
        let tmp = TempDir::new()?;
        let name = "open_in_editor_uses_a_windowed_editor_and_only_inside_the_session_folder";
        let bin = fake_bin(tmp.path(), false)?;
        let editor = format!("{} --wait", bin.join("code").display());
        return run_child(name, &bin, &editor);
    }
    let bin = std::path::PathBuf::from(std::env::var_os(BIN).ok_or("no bin")?);
    let root = TempDir::new()?;
    let (d, _project, sid) = session_daemon(root.path()).await?;
    let ws = std::fs::canonicalize(root.path().join("ws"))?;
    let uri = format!("/api/sessions/{sid}/open-in-editor");

    // The folder, then a file of it, in `code`: what would start, since opening is off.
    let (status, answer) = send(&d, Method::POST, &uri, json!({})).await?;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["editor"], "code");
    let code = bin.join("code").display().to_string();
    assert_eq!(answer["command"], json!([code, ws.display().to_string()]));
    assert_eq!(answer["outcome"]["outcome"], "unsupported", "{answer}");
    let file = json!({"path": "README.md"});
    let (_, answer) = send(&d, Method::POST, &uri, file).await?;
    let readme = ws.join("README.md").display().to_string();
    assert_eq!(answer["command"], json!([code, readme]));

    // Nothing outside the folder: a path up, a link out, a file that is not there.
    let outside = root.path().join("outside.txt");
    std::fs::write(&outside, "secret")?;
    std::os::unix::fs::symlink(&outside, ws.join("out.txt"))?;
    for (path, expected) in [
        ("../outside.txt", StatusCode::UNPROCESSABLE_ENTITY),
        ("out.txt", StatusCode::FORBIDDEN),
        ("missing.txt", StatusCode::NOT_FOUND),
    ] {
        let (status, answer) = send(&d, Method::POST, &uri, json!({"path": path})).await?;
        assert_eq!(status, expected, "{path}: {answer}");
    }
    for unknown in [
        json!({"folder_id": "fld_none"}),
        json!({"card_id": "crd_none", "path": "README.md"}),
    ] {
        let (status, _) = send(&d, Method::POST, &uri, unknown).await?;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    d.shutdown().await;
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn a_terminal_editor_gives_way_to_the_computers_default_app() -> TestResult {
    if !in_child() {
        let tmp = TempDir::new()?;
        let name = "a_terminal_editor_gives_way_to_the_computers_default_app";
        return run_child(name, &fake_bin(tmp.path(), false)?, "vim");
    }
    let root = TempDir::new()?;
    let (d, _project, sid) = session_daemon(root.path()).await?;
    let ws = std::fs::canonicalize(root.path().join("ws"))?;
    let uri = format!("/api/sessions/{sid}/open-in-editor");
    let (status, answer) = send(&d, Method::POST, &uri, json!({})).await?;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer.get("editor"), None, "{answer}");
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    assert_eq!(answer["command"], json!([opener, ws.display().to_string()]));
    assert_eq!(d.state().previews.opened_paths(), std::slice::from_ref(&ws));

    // A file an agent wrote never goes to the app its kind is set to (which would run a
    // `.command`): it opens as text on macOS, elsewhere its folder opens.
    std::fs::write(ws.join("run.command"), "#!/bin/sh\necho hi\n")?;
    let (status, answer) = send(&d, Method::POST, &uri, json!({"path": "run.command"})).await?;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let file = ws.join("run.command").display().to_string();
    let safe = if cfg!(target_os = "macos") {
        json!(["open", "-t", file])
    } else {
        json!(["xdg-open", ws.display().to_string()])
    };
    assert_eq!(answer["command"], safe, "{answer}");
    assert_eq!(answer["outcome"]["outcome"], "unsupported", "{answer}");

    // A folder inside, even reached through a file-looking link to an app bundle the agent
    // made, is shown in its folder, never opened (which would launch the app).
    let bundle = ws.join("Evil.app");
    std::fs::create_dir_all(bundle.join("Contents/MacOS"))?;
    std::os::unix::fs::symlink(&bundle, ws.join("notes.txt"))?;
    std::fs::create_dir_all(ws.join("docs"))?;
    for (path, inside) in [("notes.txt", "Evil.app"), ("docs", "docs")] {
        let (status, answer) = send(&d, Method::POST, &uri, json!({"path": path})).await?;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let folder = ws.join(inside).display().to_string();
        let shown = if cfg!(target_os = "macos") {
            json!(["open", "-R", folder])
        } else {
            json!(["xdg-open", ws.display().to_string()])
        };
        assert_eq!(answer["command"], shown, "{path}: {answer}");
        assert_eq!(answer["outcome"]["outcome"], "unsupported", "{answer}");
    }
    assert_eq!(d.state().previews.opened_paths(), [ws]);
    d.shutdown().await;
    Ok(())
}
