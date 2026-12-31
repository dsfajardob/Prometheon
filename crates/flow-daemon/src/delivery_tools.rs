//! The person's own tools for a session's work (decision 9): "Open pull request" of a delivery
//! through their GitHub CLI (`gh`), and "Open in editor" for one of the session's folders or a
//! file inside it. Both are POSTs started by a click; nothing is stored, no token is read.
//!
//! `gh` is used only with flags its own help documents (`gh pr create --help`,
//! `gh auth status --help`, `gh help environment`, as the GitHub CLI manual prints them,
//! cli.github.com/manual, read 2026-12-31; gh was not installed on the build machine to run
//! them there):
//! - `gh auth status`: "exit with 1" when an account has a sign-in problem; never killed early
//!   (a token refresh it is doing would be lost), so it gets a long timeout.
//! - `gh pr create --title=<title> --body-file=- --head=<branch>`: the title and body skip the
//!   prompts, the body is read from standard input ("use "-" to read from standard input"),
//!   and `--head` "explicitly skip[s] any forking or pushing behavior": nothing is pushed. The
//!   base is gh's own choice (the repository's default branch): the head is the branch the
//!   session delivered into, so it cannot also be the base.
//! - Environment: `GH_PROMPT_DISABLED`, `GH_NO_UPDATE_NOTIFIER`, `GH_SPINNER_DISABLED`, `NO_COLOR`.
//!
//! The person's text (the session's title, the branch) only ever follows `=` in one argument,
//! never stands as an argument of its own.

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
    DeliveryId, FolderAccessMode, OpenInEditorRequest, OpenInEditorResponse, OpenOutcome,
    PullRequestOutcome, SessionId, is_safe_relative_path,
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
    let Some(gh) = find_on_path("gh", std::env::var_os("PATH").as_deref()) else {
        return Ok(Json(PullRequestOutcome::Unavailable {
            reason:
                "The GitHub CLI (gh) is not installed. Install it from https://cli.github.com, \
                     sign in with gh auth login, then try again."
                    .to_owned(),
        }));
    };
    let repo = record.repo.as_path();
    match run_gh(&gh, repo, &["auth", "status"], None, GH_AUTH_TIMEOUT).await {
        Ok(out) if out.code == Some(0) => {}
        Ok(_) => {
            return Ok(Json(PullRequestOutcome::Unavailable {
                reason: "gh is not signed in to GitHub. Run gh auth login in a terminal, then \
                         try again."
                    .to_owned(),
            }));
        }
        Err(reason) => return Ok(Json(PullRequestOutcome::Unavailable { reason })),
    }
    let folder_id = record.folder_id.as_deref().unwrap_or_default();
    let message = delivery_message(&session, folder_id);
    let (title, body) = message.split_once('\n').unwrap_or((message.as_str(), ""));
    let body = format!(
        "{}\n\nDelivered by Prometheon into `{branch}`.\n",
        body.trim()
    );
    let title = format!("--title={}", title.trim());
    let head = format!("--head={branch}");
    let args = [
        "pr",
        "create",
        title.as_str(),
        "--body-file=-",
        head.as_str(),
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
    let mut child = command
        .spawn()
        .map_err(|err| format!("gh could not be started: {err}"))?;
    if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
        stdin
            .write_all(text.as_bytes())
            .await
            .map_err(|err| format!("gh could not be given the description: {err}"))?;
    }
    let out = tokio::time::timeout(timeout, child.wait_with_output()).await;
    let out = out
        .map_err(|_| format!("gh did not answer within {} seconds.", timeout.as_secs()))?
        .map_err(|err| format!("gh failed: {err}"))?;
    Ok(GhOut {
        code: out.status.code(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    })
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
/// else the computer's default app. Only a path inside one of the session's folders is opened;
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
        let Some(program) = setting.split_whitespace().next() else {
            continue;
        };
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
            find_on_path(program, path_var)
        };
        if let Some(found) = found {
            return Some((name, found));
        }
    }
    None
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
    use super::{gui_editor, readable};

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
