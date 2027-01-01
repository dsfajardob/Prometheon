//! The person's own tools for a session's work (decision 9): "Open pull request" of a delivery
//! through their GitHub CLI (`gh`), and "Open in editor" for one of the session's folders or a
//! file inside it. Both are POSTs started by a click; nothing is stored, no token is read.
//!
//! `gh` is used only with flags its own help documents (`gh pr create --help`,
//! `gh auth status --help`, `gh help environment`, as the GitHub CLI manual prints them,
//! cli.github.com/manual, read 2026-12-31; gh was not installed on the build machine to run
//! them there):
//! - `gh auth status --hostname=<host>`: "exit with 1" when an account has a sign-in problem
//!   (`--hostname` checks only the host of the branch's remote); given a long timeout, since a
//!   token refresh it is doing must not be cut off.
//! - `gh pr create --title=<title> --body-file=- --head=<branch> --base=<default>`: the title
//!   and body skip the prompts, the body is read from standard input ("use "-" to read from
//!   standard input"), and `--head` "explicitly skip[s] any forking or pushing behavior":
//!   nothing is pushed. The head is the remote branch the delivered branch tracks, the base the
//!   remote's default branch.
//! - Environment: `GH_PROMPT_DISABLED`, `GH_NO_UPDATE_NOTIFIER`, `GH_SPINNER_DISABLED`, `NO_COLOR`.
//!
//! Before gh is asked, Git is read (never written, and asking nothing: no terminal, askpass or
//! ssh prompt, in a process group ended after a timeout): the delivered branch must track a branch of
//! a remote that already holds the delivered commit (the person pushes it; Prometheon never
//! does), and that branch must not be the remote's default branch (a delivery straight into it
//! leaves nothing to review). The person's text (the session's title, branch names) only ever
//! follows `=` in one argument, never stands as an argument of its own.

use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    http::StatusCode,
    routing::post,
};
use flow_contracts::{
    BoardColumn, DeliveryId, DeliveryPolicy, FolderAccessMode, OpenInEditorRequest,
    OpenInEditorResponse, OpenOutcome, PullRequestOutcome, SessionCard, SessionId,
    is_safe_relative_path,
};
use flow_harnesses::platform::paths::find_on_path;
use tokio::{io::AsyncWriteExt as _, process::Command};

use crate::{
    error::Spec002ApiError, routes::AppState, session_driver::delivery_message,
    session_driver::session_folders,
};

/// How long `gh auth status` may take: it may be refreshing a token, which must not be cut off.
const GH_AUTH_TIMEOUT: Duration = Duration::from_secs(60);
/// How long `gh pr create` may take.
const GH_CREATE_TIMEOUT: Duration = Duration::from_secs(120);
/// The most of gh's own words a refusal shows.
const GH_REASON_CHARS: usize = 600;
/// How long a read of Git may take (the remote's default branch may be asked over the network).
const GIT_READ_TIMEOUT: Duration = Duration::from_secs(30);

/// Editors that open a window of their own, by program name: a terminal editor (`vim`, `nano`)
/// cannot open from the app, so the computer's default app opens the path instead.
const GUI_EDITORS: &[&str] = &[
    "code",
    "code-insiders",
    "codium",
    "cursor",
    "windsurf",
    "zed",
    "subl",
    "idea",
    "webstorm",
    "pycharm",
    "goland",
    "clion",
    "rider",
    "rubymine",
    "phpstorm",
    "fleet",
    "nvim-qt",
    "gvim",
    "mvim",
    "kate",
    "gedit",
    "mate",
    "bbedit",
];

pub fn delivery_tools_router() -> Router<AppState> {
    Router::new()
        .route(
            "/sessions/{id}/deliveries/{delivery_id}/pull-request",
            post(open_pull_request),
        )
        .route("/sessions/{id}/open-in-editor", post(open_in_editor))
}

/// Asks the person's `gh` to open a pull request of the delivery's branch: first whether `gh`
/// is there and signed in (asked now, for this click only), then `gh pr create`. Always 200
/// with what came of it; 404 for a delivery the session does not have.
async fn open_pull_request(
    State(state): State<AppState>,
    AxumPath((id, delivery_id)): AxumPath<(String, String)>,
) -> Result<Json<PullRequestOutcome>, Spec002ApiError> {
    let (sid, delivery_id) = (SessionId::new(id), DeliveryId::new(delivery_id));
    let found = (state.workspaces)
        .search(&state.db, false, |entry, store| {
            let sid = sid.clone();
            async move {
                let db = store.db();
                let Some(session) = db.get_session(&sid, Some((&entry.id, &entry.name))).await?
                else {
                    return Ok(None);
                };
                Ok(Some((session, db.list_session_deliveries(&sid).await?)))
            }
        })
        .await?;
    let (session, records) = found.into_write_result(format!("Session '{sid}' not found"))?;
    let Some(record) = records.into_iter().find(|r| r.delivery_id == delivery_id) else {
        return Err(Spec002ApiError::not_found(format!(
            "Delivery '{delivery_id}' not found in session '{sid}'"
        )));
    };
    if record.taken_back.is_some() {
        let reason = "This delivery was taken back: there is nothing to propose.".to_owned();
        return Ok(Json(PullRequestOutcome::Failed { reason }));
    }
    let branch = record.target_branch.trim();
    if branch.is_empty() || branch.starts_with('-') || branch.chars().any(char::is_control) {
        let reason = format!("'{branch}' cannot be proposed as a pull request.");
        return Ok(Json(PullRequestOutcome::Failed { reason }));
    }
    let repo = record.repo.as_path();
    let remote = match pull_request_branches(repo, branch, &record.delivered_head).await {
        Ok(remote) => remote,
        Err(reason) => return Ok(Json(PullRequestOutcome::Unavailable { reason })),
    };
    let Some(gh) = find_program("gh", std::env::var_os("PATH").as_deref()) else {
        return Ok(Json(PullRequestOutcome::Unavailable {
            reason:
                "The GitHub CLI (gh) is not installed. Install it from https://cli.github.com, \
                     sign in with gh auth login, then try again."
                    .to_owned(),
        }));
    };
    let host = remote
        .host
        .as_deref()
        .map(|host| format!("--hostname={host}"));
    let mut status = vec!["auth", "status"];
    status.extend(host.as_deref());
    match run_gh(&gh, repo, &status, None, GH_AUTH_TIMEOUT).await {
        Ok(out) if out.code == Some(0) => {}
        Ok(out) => {
            let mut reason = format!(
                "gh is not signed in to {}. Run gh auth login in a terminal, then try again.",
                remote.host.as_deref().unwrap_or("GitHub")
            );
            if let Some(words) = readable(&out.stderr).or_else(|| readable(&out.stdout)) {
                reason = format!("{reason}\n{words}");
            }
            return Ok(Json(PullRequestOutcome::Unavailable { reason }));
        }
        Err(reason) => return Ok(Json(PullRequestOutcome::Unavailable { reason })),
    }
    // The pull request says what this delivery landed: its cards, or the folder's Done cards
    // when an older record did not keep them.
    let folder_id = record.folder_id.as_deref().unwrap_or_default();
    let landed: Vec<&SessionCard> = match &record.cards {
        Some(ids) => (session.cards.iter())
            .filter(|c| ids.contains(&c.id))
            .collect(),
        None => (session.cards.iter())
            .filter(|c| c.column == BoardColumn::Done && c.taken_back_delivery_id.is_none())
            .filter(|c| c.folder_id.as_deref().is_none_or(|f| f == folder_id))
            .collect(),
    };
    let one_card = session.delivery_policy == DeliveryPolicy::AfterEachCard
        && record.change_sets.as_ref().is_none_or(Vec::is_empty);
    let message = delivery_message(&session, &landed, one_card);
    let (title, body) = message.split_once('\n').unwrap_or((message.as_str(), ""));
    let body = format!(
        "{}\n\nDelivered by Prometheon into `{branch}`.\n",
        body.trim()
    );
    let title = format!("--title={}", title.trim());
    let head = format!("--head={}", remote.head);
    let base = format!("--base={}", remote.base);
    let args = [
        "pr",
        "create",
        title.as_str(),
        "--body-file=-",
        head.as_str(),
        base.as_str(),
    ];
    let out = match run_gh(&gh, repo, &args, Some(body.trim_start()), GH_CREATE_TIMEOUT).await {
        Ok(out) => out,
        Err(reason) => return Ok(Json(PullRequestOutcome::Failed { reason })),
    };
    if out.code != Some(0) {
        let words = readable(&out.stderr).or_else(|| readable(&out.stdout));
        let reason = words.unwrap_or_else(|| "gh could not open the pull request.".to_owned());
        return Ok(Json(PullRequestOutcome::Failed { reason }));
    }
    let url = (out.stdout.lines().rev())
        .map(str::trim)
        .find(|line| line.starts_with("https://") || line.starts_with("http://"));
    Ok(Json(match url {
        Some(url) => PullRequestOutcome::Opened {
            url: url.to_owned(),
        },
        None => PullRequestOutcome::Failed {
            reason: "gh finished but printed no pull request address.".to_owned(),
        },
    }))
}

struct GhOut {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// Runs `gh` in `repo` with `args` (standard input `input`, else closed), as the person's own
/// gh with its prompts, update notice, spinner and colours off; `Err` in words when it could
/// not start or took longer than `timeout`.
async fn run_gh(
    gh: &Path,
    repo: &Path,
    args: &[&str],
    input: Option<&str>,
    timeout: Duration,
) -> Result<GhOut, String> {
    let mut command = Command::new(gh);
    command
        .args(args)
        .current_dir(repo)
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GH_SPINNER_DISABLED", "1")
        .env("NO_COLOR", "1")
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // Its own process group, so a timeout ends whatever gh started too.
    flow_harnesses::configure_process_group(&mut command);
    let mut child = command
        .spawn()
        .map_err(|err| format!("gh could not be started: {err}"))?;
    let pid = child.id();
    if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
        // gh that ended before reading says why on its own output, read below.
        let _ = stdin.write_all(text.as_bytes()).await;
    }
    let out = tokio::time::timeout(timeout, child.wait_with_output()).await;
    let Ok(out) = out else {
        if let Some(pid) = pid {
            let _ = flow_harnesses::terminate_process_group(pid, 500).await;
        }
        return Err(format!(
            "gh did not answer within {} seconds.",
            timeout.as_secs()
        ));
    };
    let out = out.map_err(|err| format!("gh failed: {err}"))?;
    Ok(GhOut {
        code: out.status.code(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    })
}

/// Where a pull request of a delivered branch goes on its remote.
struct RemoteBranches {
    /// The remote branch the delivered branch tracks: the pull request's head.
    head: String,
    /// The remote's default branch: its base.
    base: String,
    /// The remote's host, when its address names one (`github.com`).
    host: Option<String>,
}

/// Reads Git (never writes it, never pushes) for where a pull request of `branch` goes: the
/// remote branch it tracks must already hold `delivered` and must not be the remote's default
/// branch. `Err` says in words what the person can do.
async fn pull_request_branches(
    repo: &Path,
    branch: &str,
    delivered: &str,
) -> Result<RemoteBranches, String> {
    let push_first = format!(
        "Push {branch} first: the pull request is opened from the branch on GitHub, and \
         Prometheon never pushes. Run git push -u origin {branch} in a terminal, then try again."
    );
    let remote_key = format!("branch.{branch}.remote");
    let merge_key = format!("branch.{branch}.merge");
    let remote = git_read(repo, &["config", "--get", &remote_key]).await;
    let merge = git_read(repo, &["config", "--get", &merge_key]).await;
    let (Some(remote), Some(merge)) = (remote, merge) else {
        return Err(push_first);
    };
    let head = merge
        .strip_prefix("refs/heads/")
        .unwrap_or(&merge)
        .to_owned();
    if remote == "." || !plain_name(&remote) || !plain_name(&head) {
        return Err(push_first);
    }
    let upstream = format!("{branch}@{{upstream}}");
    let Some(tracking) = git_read(repo, &["rev-parse", "--symbolic-full-name", &upstream]).await
    else {
        return Err(push_first);
    };
    let holds = git_code(repo, &["merge-base", "--is-ancestor", delivered, &tracking]).await;
    if holds != Some(0) {
        return Err(format!(
            "Push {branch} first: {remote}/{head} does not have the delivered work yet, and \
             Prometheon never pushes. Run git push in a terminal, then try again."
        ));
    }
    let Some(base) = remote_default_branch(repo, &remote).await else {
        return Err(format!(
            "The default branch of {remote} is not known here. Run git remote set-head {remote} \
             --auto in a terminal, then try again."
        ));
    };
    if base == head {
        return Err(format!(
            "Delivered straight to {base}: there is nothing to review in a pull request."
        ));
    }
    let address = git_read(repo, &["remote", "get-url", &remote]).await;
    let host = address.as_deref().and_then(remote_host);
    Ok(RemoteBranches { head, base, host })
}

/// The default branch of `remote`: the one its `HEAD` names here, else the one it says it has.
async fn remote_default_branch(repo: &Path, remote: &str) -> Option<String> {
    let local = format!("refs/remotes/{remote}/HEAD");
    let prefix = format!("refs/remotes/{remote}/");
    let named = git_read(repo, &["symbolic-ref", "--quiet", &local]).await;
    if let Some(name) = named.as_deref().and_then(|n| n.strip_prefix(&prefix)) {
        return plain_name(name).then(|| name.to_owned());
    }
    let ssh = batch_ssh(
        std::env::var("GIT_SSH_COMMAND").ok().as_deref(),
        git_read(repo, &["config", "--get", "core.sshCommand"])
            .await
            .as_deref(),
        std::env::var_os("GIT_SSH").is_some(),
    );
    let args = ["ls-remote", "--symref", remote, "HEAD"];
    let said = git_out(repo, &args, ssh.as_deref()).await?;
    let said = String::from_utf8_lossy(&said.stdout).into_owned();
    let line = said.lines().find(|line| line.starts_with("ref: "))?;
    let name = line
        .strip_prefix("ref: refs/heads/")?
        .split('\t')
        .next()?
        .trim();
    plain_name(name).then(|| name.to_owned())
}

/// The host of a remote address (`https://host/…`, `ssh://user@host/…`, `user@host:path`), when
/// it is a plain host name.
fn remote_host(address: &str) -> Option<String> {
    let rest = match address.split_once("://") {
        Some((_, rest)) => rest,
        None if !address.contains(['/', '\\']) || address.find(':') < address.find('/') => address,
        None => return None,
    };
    let authority = rest.split(['/', ':']).next()?;
    let host = authority.rsplit('@').next()?.to_lowercase();
    let plain = !host.is_empty()
        && !host.starts_with(['-', '.'])
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    plain.then_some(host)
}

/// A branch or remote name that is safe as one argument's value: no leading `-`, no spaces or
/// control characters.
fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && !name.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// The ssh command for a Git network read that must never ask for a password or passphrase:
/// the person's own (`GIT_SSH_COMMAND`, else `core.sshCommand`) or `ssh`, with `-o
/// BatchMode=yes` added; `None` when they use `GIT_SSH` alone, which takes no options.
fn batch_ssh(
    env_command: Option<&str>,
    config_command: Option<&str>,
    git_ssh: bool,
) -> Option<String> {
    let own = [env_command, config_command]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|command| !command.is_empty());
    match own {
        Some(command) => Some(format!("{command} -o BatchMode=yes")),
        None if git_ssh => None,
        None => Some("ssh -o BatchMode=yes".to_owned()),
    }
}

/// `git <args>` in `repo`, read only and asking nothing; its output when it succeeds.
async fn git_read(repo: &Path, args: &[&str]) -> Option<String> {
    let out = git_out(repo, args, None).await?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (out.status.success() && !text.is_empty()).then_some(text)
}

/// `git <args>` in `repo`, read only; its exit code.
async fn git_code(repo: &Path, args: &[&str]) -> Option<i32> {
    git_out(repo, args, None).await?.status.code()
}

/// Runs `git <args>` in `repo` asking nothing: no terminal or askpass prompt, and ssh as
/// `ssh_command` (a batch command, [`batch_ssh`]) when given. In its own process group, all of
/// it ended after [`GIT_READ_TIMEOUT`].
async fn git_out(
    repo: &Path,
    args: &[&str],
    ssh_command: Option<&str>,
) -> Option<std::process::Output> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_ASKPASS", "")
        .env("SSH_ASKPASS_REQUIRE", "never")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    if let Some(ssh) = ssh_command {
        command.env("GIT_SSH_COMMAND", ssh);
    }
    flow_harnesses::configure_process_group(&mut command);
    let child = command.spawn().ok()?;
    let pid = child.id();
    let Ok(out) = tokio::time::timeout(GIT_READ_TIMEOUT, child.wait_with_output()).await else {
        if let Some(pid) = pid {
            let _ = flow_harnesses::terminate_process_group(pid, 500).await;
        }
        return None;
    };
    out.ok()
}

/// `name` on `path_var`, or on Windows with one of the `PATHEXT` endings (`gh.exe`).
fn find_program(name: &str, path_var: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    if let Some(found) = find_on_path(name, path_var) {
        return Some(found);
    }
    if !cfg!(windows) {
        return None;
    }
    let exts = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_owned());
    (exts.split(';').map(str::trim).filter(|ext| !ext.is_empty()))
        .find_map(|ext| find_on_path(&format!("{name}{}", ext.to_lowercase()), path_var))
}

/// gh's own words, on at most a few lines, control characters taken out; `None` when empty.
fn readable(text: &str) -> Option<String> {
    let lines: Vec<String> = (text.lines())
        .map(|line| line.chars().filter(|c| !c.is_control()).collect::<String>())
        .map(|line| line.trim().to_owned())
        .filter(|line| !line.is_empty())
        .collect();
    let words = lines.join("\n");
    if words.is_empty() {
        return None;
    }
    if words.chars().count() <= GH_REASON_CHARS {
        return Some(words);
    }
    let cut: String = words.chars().take(GH_REASON_CHARS - 1).collect();
    Some(format!("{}…", cut.trim_end()))
}

/// Opens one of the session's folders, or a file inside it (inside the card's own checkout
/// when `card_id` names a card that still has one), in the person's editor:
/// `$VISUAL`, else `$EDITOR`, when it is an editor with a window of its own ([`GUI_EDITORS`]),
/// else the computer's default app for a folder and, for a file, never the app its kind is set
/// to (which may run it) but [`file_opener`]. Only a path inside one of the session's folders is opened;
/// anything else answers 403 (outside) or 404 (missing). With opening turned off
/// (`FLOW_DISABLE_OS_OPEN`, or a test daemon) nothing starts and the answer says what would.
async fn open_in_editor(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<OpenInEditorRequest>,
) -> Result<Json<OpenInEditorResponse>, Spec002ApiError> {
    let sid = SessionId::new(id);
    let found = (state.workspaces)
        .search(&state.db, false, |entry, store| {
            let sid = sid.clone();
            async move {
                let project = Some((&entry.id, entry.name.as_str()));
                let Some(session) = store.db().get_session(&sid, project).await? else {
                    return Ok(None);
                };
                let folders = session_folders(&store, &session).await?;
                Ok(Some((session, folders, store.paths().clone())))
            }
        })
        .await?;
    let (session, folders, paths) =
        found.into_write_result(format!("Session '{sid}' not found"))?;
    let folder = match &req.folder_id {
        Some(id) => folders.iter().find(|f| &f.id == id),
        None => (folders.iter())
            .find(|f| f.access == FolderAccessMode::ReadWrite && f.is_git_repo == Some(true))
            .or_else(|| folders.first()),
    };
    let Some(folder) = folder else {
        return Err(Spec002ApiError::not_found(
            "That folder is not one of the session's folders.",
        ));
    };
    // A card's own checkout holds its version of the file while it is there.
    let card = match &req.card_id {
        Some(id) => match session.cards.iter().find(|c| &c.id == id) {
            Some(card) => Some(card),
            None => {
                return Err(Spec002ApiError::not_found(
                    "That card is not in the session.",
                ));
            }
        },
        None => None,
    };
    let checkout = card.and_then(|c| paths.card_worktree(&sid, &folder.id, &c.id));
    let root = match checkout {
        Some(dir) if tokio::fs::metadata(&dir).await.is_ok_and(|m| m.is_dir()) => dir,
        Some(_) | None => folder.path.clone(),
    };
    let target = inside_folder(&root, req.path.as_deref()).await?;
    let no_open =
        std::env::var_os(crate::cli::NO_OPEN_ENV).is_some() || !state.previews.opens_apps();
    let shown = target.display().to_string();
    let turned_off = || OpenOutcome::Unsupported {
        manual_guidance: format!(
            "Opening apps is turned off on this computer. Open it by hand: {shown}"
        ),
    };
    let editor = gui_editor(
        std::env::var("VISUAL").ok().as_deref(),
        std::env::var("EDITOR").ok().as_deref(),
        std::env::var_os("PATH").as_deref(),
    );
    if let Some((name, program)) = editor {
        let command = vec![program.display().to_string(), shown.clone()];
        let outcome = if no_open {
            turned_off()
        } else {
            start_editor(&program, &target)
        };
        return Ok(Json(OpenInEditorResponse {
            outcome,
            editor: Some(name),
            command,
        }));
    }
    // Only the session's folder itself goes to the computer's default app. A file an agent
    // wrote could be run by the app its kind is set to (`.command`, `.jar`, `.bat`, `.js`), and
    // a folder inside (perhaps reached through a link) could be an app bundle that `open`
    // launches: a file opens as text or is shown in its folder, a folder is shown, never opened.
    let root_itself = tokio::fs::canonicalize(&root).await.ok().as_ref() == Some(&target);
    if !target.is_dir() || !root_itself || is_bundle(&target) {
        let command = if target.is_dir() {
            reveal_command(&target)
        } else {
            file_opener(&target)
        };
        let outcome = if no_open {
            turned_off()
        } else {
            start_command(&command)
        };
        return Ok(Json(OpenInEditorResponse {
            outcome,
            editor: None,
            command,
        }));
    }
    let command = vec![default_opener().to_owned(), shown.clone()];
    let opened = state.previews.open_local_path(target.clone()).await;
    let outcome = match opened {
        Ok(()) if no_open => turned_off(),
        Ok(()) => OpenOutcome::Opened,
        Err(err) => OpenOutcome::Failed {
            reason: err.0.detail,
        },
    };
    Ok(Json(OpenInEditorResponse {
        outcome,
        editor: None,
        command,
    }))
}

/// The canonical path of `rel` inside `root` (`root` itself when `None`); 422 for a path that is
/// not a plain relative one, 403 for one that leads outside `root` (through a link too), 404 for
/// one that is not there.
async fn inside_folder(root: &Path, rel: Option<&str>) -> Result<PathBuf, Spec002ApiError> {
    let missing = || Spec002ApiError::not_found("That file is not in the session's folder.");
    let root = tokio::fs::canonicalize(root).await.map_err(|_| missing())?;
    let Some(rel) = rel.map(str::trim).filter(|rel| !rel.is_empty()) else {
        return Ok(root);
    };
    if !is_safe_relative_path(rel) {
        return Err(Spec002ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Only a file inside the session's folder can be opened.",
            Vec::new(),
        ));
    }
    let path = tokio::fs::canonicalize(root.join(rel))
        .await
        .map_err(|_| missing())?;
    if !path.starts_with(&root) {
        return Err(Spec002ApiError::new(
            StatusCode::FORBIDDEN,
            "Only a file inside the session's folder can be opened.",
            Vec::new(),
        ));
    }
    Ok(path)
}

/// The person's editor with a window of its own: the first of `visual` and `editor` whose
/// program (its first word) is one of [`GUI_EDITORS`] and is found (a full path, else on
/// `path_var`), as its name and program. Its other words are left out: they may ask it to wait.
fn gui_editor(
    visual: Option<&str>,
    editor: Option<&str>,
    path_var: Option<&std::ffi::OsStr>,
) -> Option<(String, PathBuf)> {
    for setting in [visual, editor].into_iter().flatten() {
        let Some(program) = editor_program(setting) else {
            continue;
        };
        let program = program.as_str();
        let file = Path::new(program)
            .file_name()?
            .to_string_lossy()
            .to_lowercase();
        let name = (file.strip_suffix(".exe"))
            .or_else(|| file.strip_suffix(".cmd"))
            .unwrap_or(&file)
            .to_owned();
        if !GUI_EDITORS.contains(&name.as_str()) {
            continue;
        }
        let found = if Path::new(program).is_absolute() {
            Path::new(program).is_file().then(|| PathBuf::from(program))
        } else if program.contains(['/', '\\']) {
            None
        } else {
            find_program(program, path_var)
        };
        if let Some(found) = found {
            return Some((name, found));
        }
    }
    None
}

/// The program of an editor setting: a quoted first word, else the longest run of its words that
/// is a file there (`/Applications/Visual Studio Code.app/…/code --wait`), else its first word.
fn editor_program(setting: &str) -> Option<String> {
    let setting = setting.trim();
    for quote in ['"', '\''] {
        if let Some(rest) = setting.strip_prefix(quote) {
            return rest
                .split_once(quote)
                .map(|(program, _)| program.to_owned());
        }
    }
    let words: Vec<&str> = setting.split(' ').collect();
    let first = setting.split_whitespace().next()?;
    if Path::new(first).is_absolute() {
        for end in (1..=words.len()).rev() {
            let candidate = words.get(..end).unwrap_or_default().join(" ");
            if Path::new(&candidate).is_file() {
                return Some(candidate);
            }
        }
    }
    Some(first.to_owned())
}

/// Starts `program` on `target`, detached from the request; its exit is awaited in the
/// background so it leaves nothing behind.
fn start_editor(program: &Path, target: &Path) -> OpenOutcome {
    let mut command = Command::new(program);
    command
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match command.spawn() {
        Ok(mut child) => {
            tokio::spawn(async move {
                let _ = child.wait().await;
            });
            OpenOutcome::Opened
        }
        Err(err) => OpenOutcome::Failed {
            reason: format!("{} could not be started: {err}", program.display()),
        },
    }
}

/// Whether `path` is named like a macOS bundle, which `open` would launch rather than show.
fn is_bundle(path: &Path) -> bool {
    const BUNDLES: &[&str] = &[
        "app",
        "appex",
        "bundle",
        "framework",
        "kext",
        "plugin",
        "prefpane",
        "saver",
        "service",
        "workflow",
        "xpc",
        "qlgenerator",
        "mdimporter",
    ];
    (path.extension())
        .map(|ext| ext.to_string_lossy().to_lowercase())
        .is_some_and(|ext| BUNDLES.contains(&ext.as_str()))
}

/// How a folder inside the session's folder is shown without opening it: selected in Finder
/// (`open -R`) or Explorer (`explorer /select,`), elsewhere the folder that holds it opened.
fn reveal_command(path: &Path) -> Vec<String> {
    let shown = path.display().to_string();
    if cfg!(target_os = "macos") {
        vec!["open".to_owned(), "-R".to_owned(), shown]
    } else if cfg!(windows) {
        vec!["explorer".to_owned(), format!("/select,{shown}")]
    } else {
        let folder = path.parent().unwrap_or(path).display().to_string();
        vec!["xdg-open".to_owned(), folder]
    }
}

/// How a file opens without an editor of the person's, never by the app its kind is set to
/// (which may run it): on macOS in the text editor (`open -t`), on Windows shown selected in
/// its folder (`explorer /select,`), elsewhere its folder opened.
fn file_opener(file: &Path) -> Vec<String> {
    let shown = file.display().to_string();
    if cfg!(target_os = "macos") {
        vec!["open".to_owned(), "-t".to_owned(), shown]
    } else if cfg!(windows) {
        vec!["explorer".to_owned(), format!("/select,{shown}")]
    } else {
        let folder = file.parent().unwrap_or(file).display().to_string();
        vec!["xdg-open".to_owned(), folder]
    }
}

/// Starts `command` (its program, then its arguments), detached like [`start_editor`].
fn start_command(command: &[String]) -> OpenOutcome {
    let Some((program, args)) = command.split_first() else {
        return OpenOutcome::Failed {
            reason: "Nothing to open it with.".to_owned(),
        };
    };
    let mut child = Command::new(program);
    child
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match child.spawn() {
        Ok(mut child) => {
            tokio::spawn(async move {
                let _ = child.wait().await;
            });
            OpenOutcome::Opened
        }
        Err(err) => OpenOutcome::Failed {
            reason: format!("{program} could not be started: {err}"),
        },
    }
}

/// The computer's own opener, by name, as the answer shows it.
const fn default_opener() -> &'static str {
    if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(windows) {
        "start"
    } else {
        "xdg-open"
    }
}

#[cfg(test)]
mod tests {
    use super::{batch_ssh, gui_editor, readable, remote_host};

    #[cfg(unix)]
    #[test]
    fn only_an_editor_with_its_own_window_that_is_there_is_picked()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile_dir()?;
        let code = dir.join("code");
        std::fs::write(&code, "#!/bin/sh\n")?;
        let executable = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(&code, executable)?;
        let path = Some(dir.as_os_str());
        let picked = gui_editor(None, Some("code --wait"), path);
        assert_eq!(picked, Some(("code".to_owned(), code.clone())));
        // A terminal editor, or one that is not installed, is passed over.
        assert_eq!(gui_editor(Some("vim"), Some("nano"), path), None);
        assert_eq!(gui_editor(Some("zed"), None, path), None);
        assert_eq!(
            gui_editor(Some("vim"), Some("code"), path),
            Some(("code".to_owned(), code))
        );
        assert_eq!(gui_editor(Some("./code"), None, path), None);
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn an_editor_path_with_spaces_or_quotes_is_one_program()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile_dir()?.join("Visual Studio Code.app");
        std::fs::create_dir_all(&dir)?;
        let code = dir.join("code");
        std::fs::write(&code, "#!/bin/sh\n")?;
        let executable = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(&code, executable)?;
        let shown = code.display().to_string();
        let picked = gui_editor(None, Some(&format!("{shown} --wait")), None);
        assert_eq!(picked, Some(("code".to_owned(), code.clone())));
        let quoted = gui_editor(Some(&format!("'{shown}' -w")), None, None);
        assert_eq!(quoted, Some(("code".to_owned(), code)));
        std::fs::remove_dir_all(dir.parent().ok_or("no parent")?)?;
        Ok(())
    }

    #[test]
    fn a_remote_address_names_its_host() {
        let host = |address: &str| remote_host(address);
        assert_eq!(
            host("https://github.com/o/r.git").as_deref(),
            Some("github.com")
        );
        assert_eq!(
            host("git@github.com:o/r.git").as_deref(),
            Some("github.com")
        );
        assert_eq!(
            host("ssh://git@GHE.example.com:22/o/r").as_deref(),
            Some("ghe.example.com")
        );
        assert_eq!(host("/srv/git/r.git"), None);
        assert_eq!(host("../origin.git"), None);
        assert_eq!(host("https://-x/o/r"), None);
    }

    #[test]
    fn a_network_read_never_lets_ssh_ask() {
        let batch = |env: Option<&str>, config: Option<&str>, git_ssh: bool| {
            batch_ssh(env, config, git_ssh)
        };
        assert_eq!(
            batch(None, None, false).as_deref(),
            Some("ssh -o BatchMode=yes")
        );
        let own = "ssh -i ~/.ssh/work";
        let expected = Some("ssh -i ~/.ssh/work -o BatchMode=yes");
        assert_eq!(batch(Some(own), Some("other"), false).as_deref(), expected);
        assert_eq!(batch(None, Some(own), true).as_deref(), expected);
        assert_eq!(batch(Some("  "), None, true), None);
    }

    #[test]
    fn gh_words_are_kept_readable() {
        assert_eq!(readable("  \n"), None);
        let said = "\u{1b}[31mpull request create failed\n\nGraphQL: No commits";
        assert_eq!(
            readable(said).as_deref(),
            Some("[31mpull request create failed\nGraphQL: No commits")
        );
    }

    fn tempfile_dir() -> std::io::Result<std::path::PathBuf> {
        let dir = std::env::temp_dir().join(format!(
            "prometheon-editor-{}-{}",
            std::process::id(),
            flow_contracts::now_utc_ms()
        ));
        std::fs::create_dir_all(&dir)?;
        Ok(dir)
    }
}
