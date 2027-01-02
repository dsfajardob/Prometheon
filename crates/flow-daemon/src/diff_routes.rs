//! A card's diff for the review screen (DIFF-03): the files of its diff in one linked folder,
//! a window of a file's lines, a picture's bytes, and the files the user marked viewed.
//!
//! The diff is made once from Git when the card's work is put on its branch (the session driver)
//! or when `POST …/diff` asks for it, masked and cut as a change set's diff is, and stored in the
//! session's `changes` folder with the pictures it shows (CHANGES-06). The GETs read only the
//! store opened read-only, those files and the branch heads in the repository's files: they start
//! no process. A stored diff behind the card's branch is not served; `POST …/diff` makes it again.
//! More lines and one file with its hunks, large or generated (DIFF-05B), are POSTs that read Git.
//! `PUT viewed-files` writes only the marks.

use std::{
    collections::HashMap,
    ffi::OsStr,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query, State, rejection::QueryRejection},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use flow_contracts::{
    CHANGE_SET_DIFF_SECONDS, CHANGE_SET_FILE_MAX_BYTES, CHANGE_SET_MAX_FILES, CardDiffFile,
    CardDiffResponse, CardFolderCommits, CardId, ChangeSetId, ContractError, DiffFileStatus,
    DiffLinesResponse, FieldValidationError, LinkedFolder, Session, SessionCard, SessionId,
    UpdateViewedFilesRequest, card_branch_name, is_safe_relative_path, session_branch_name,
};
use flow_engine::{
    asset_probe::{probe_file_type, type_named_by},
    mask_secrets, passive_mime,
    session_engine::change_sets::{
        change_summary, fit_change_files, mask_change_files, mask_lines,
    },
};
use flow_git_cas::{
    CardDiffFiles, DiffFrom, MAX_WINDOW_LINES,
    diff::{
        MAX_RAW_FILE_BYTES, MISSING_AT_COMMIT_SUFFIX, card_diff_of_file, card_diff_within, one_file,
    },
    file_lines, file_raw,
};
use serde::Deserialize;

use crate::{
    change_sets::{LIMITS, reanchor_and_store, write_change_file},
    change_sets_routes::read_kept_bytes,
    delivery_routes::refused,
    error::Spec002ApiError,
    folder_probe::{branch_head_readonly, detect_git_repo_readonly, refs_are_reftable},
    routes::AppState,
    session_driver::session_folders,
    sessions_db::CommentSubject,
    sessions_routes::find_session_store_for_write,
    workspace_stores::WorkspaceStore,
};

type ApiResult<T> = Result<T, Spec002ApiError>;

pub fn diff_router() -> Router<AppState> {
    Router::new()
        .route(
            "/sessions/{id}/cards/{card_id}/diff",
            get(get_diff).post(post_diff),
        )
        .route(
            "/sessions/{id}/cards/{card_id}/diff/lines",
            post(post_lines),
        )
        .route("/sessions/{id}/cards/{card_id}/diff/raw", get(get_raw))
        .route(
            "/sessions/{id}/cards/{card_id}/viewed-files",
            put(put_viewed_files),
        )
}

#[derive(Deserialize)]
struct DiffQuery {
    folder: Option<String>,
    since: Option<String>,
    path: Option<String>,
    commit: Option<String>,
}

#[derive(Deserialize)]
struct FileQuery {
    folder: Option<String>,
    path: String,
    commit: String,
    start: Option<u32>,
    count: Option<u32>,
}

/// One card of a session and the linked folder its diff is read in.
struct CardInFolder {
    store: Arc<WorkspaceStore>,
    session_id: SessionId,
    card_id: CardId,
    folder_id: String,
    repo: PathBuf,
    card_branch: Option<String>,
    session_branch: String,
    commits: Option<CardFolderCommits>,
}

/// 422 naming `field`: a bad query or body field.
pub(crate) fn bad(field: &str, code: &str, why: &str) -> Spec002ApiError {
    let field = FieldValidationError {
        field: field.to_owned(),
        code: code.to_owned(),
        message: why.to_owned(),
    };
    Spec002ApiError::unprocessable(why, vec![field])
}

/// A query value that is missing or cannot be read answers 422 like any other bad query.
pub(crate) fn read_query<T>(query: Result<Query<T>, QueryRejection>) -> ApiResult<T> {
    query
        .map(|Query(q)| q)
        .map_err(|r| bad("query", "bad_query", &r.body_text()))
}

fn diff_changed() -> Spec002ApiError {
    let why = "The card's diff changed since it was loaded; load it again.";
    refused("commit", "diff_changed", why.to_owned())
}

/// A path missing at the asked commit is 404; any other refusal Git returned cleanly (no shared
/// history, submodule, file over its cap) is 409 with that one sentence; unexpected Git failures
/// are logged and answered with one plain sentence, never Git's stderr or an absolute path.
pub(crate) fn git_err(err: ContractError) -> Spec002ApiError {
    match err {
        ContractError::InvalidInput(why) if why.ends_with(MISSING_AT_COMMIT_SUFFIX) => {
            Spec002ApiError::not_found(why)
        }
        ContractError::InvalidInput(why) => refused("diff", "diff_unavailable", why),
        other @ (ContractError::Io(_)
        | ContractError::Git(_)
        | ContractError::GitHookRejected { .. }
        | ContractError::GitSigningBlocked { .. }
        | ContractError::Cas(_)
        | ContractError::Harness(_)
        | ContractError::Database(_)
        | ContractError::Cancelled
        | ContractError::Other(_)) => {
            tracing::error!(error = %other, "a diff read from git failed");
            Spec002ApiError::internal("Git could not read this diff.")
        }
    }
}

fn card_in_folder(
    store: Arc<WorkspaceStore>,
    session: &Session,
    card: &SessionCard,
    folder: LinkedFolder,
) -> CardInFolder {
    let binding = (session.folder_bindings.iter().flatten()).find(|b| b.folder_id == folder.id);
    let commits = (card.folder_commits.iter().flatten()).find(|c| c.folder_id == folder.id);
    CardInFolder {
        card_branch: card_branch_name(&session.id, &card.code),
        session_branch: (binding.and_then(|b| b.session_branch.clone()))
            .unwrap_or_else(|| session_branch_name(&session.id)),
        commits: commits.cloned(),
        store,
        session_id: session.id.clone(),
        card_id: card.id.clone(),
        folder_id: folder.id,
        repo: folder.path,
    }
}

/// The card's first folder of `session` whose stored diff is not empty, falling back to
/// `card.folder_id` or the session's first folder when none is.
pub(crate) async fn default_comment_folder_id(
    store: &Arc<WorkspaceStore>,
    session: &Session,
    card: &SessionCard,
) -> ApiResult<String> {
    let folders = session_folders(store, session).await?;
    let own = |f: &&LinkedFolder| card.folder_id.as_deref() == Some(f.id.as_str());
    let others = folders.iter().filter(|f| !own(f));
    let candidates: Vec<&LinkedFolder> = folders.iter().filter(own).chain(others).collect();
    for folder in &candidates {
        let cif = card_in_folder(Arc::clone(store), session, card, (*folder).clone());
        if stored_diff(&cif, false)
            .await
            .is_some_and(|d| !d.files.is_empty())
        {
            return Ok(cif.folder_id);
        }
    }
    (candidates.first().map(|f| f.id.clone()))
        .ok_or_else(|| Spec002ApiError::not_found("This session has no folder."))
}

/// Makes and keeps `card_id`'s diffs in `folder_id` right after the session driver put the card's
/// work on its branch: the whole one, and the one since its last review when one is recorded.
/// A failure is logged and never fails the card's step.
pub(crate) async fn keep_card_diffs(
    store: &Arc<WorkspaceStore>,
    sid: &SessionId,
    card_id: &CardId,
    folder_id: &str,
) {
    let kept = async {
        let Some(session) = store.db().get_session(sid, None).await? else {
            return Ok(());
        };
        let folders = session_folders(store, &session).await?;
        let card = session.cards.iter().find(|c| &c.id == card_id);
        let folder = folders.into_iter().find(|f| f.id == folder_id);
        let (Some(card), Some(folder)) = (card, folder) else {
            return Ok(());
        };
        let card = card_in_folder(Arc::clone(store), &session, card, folder);
        make_card_diff(&card, false).await?;
        if card
            .commits
            .as_ref()
            .is_some_and(|c| c.reviewed_sha.is_some())
        {
            make_card_diff(&card, true).await?;
        }
        Ok::<_, Spec002ApiError>(())
    };
    let limit = std::time::Duration::from_secs(CHANGE_SET_DIFF_SECONDS);
    match tokio::time::timeout(limit, kept).await {
        Ok(Ok(())) => {}
        Ok(Err(err)) => {
            tracing::warn!(session = %sid, card = %card_id, error = ?err, "a card's diff not kept");
        }
        Err(_) => {
            tracing::warn!(session = %sid, card = %card_id, "a card's diff took too long to make");
        }
    }
}

/// Where the card's diff in its folder is stored: the one since its last review, or the whole.
fn kept_file(card: &CardInFolder, since: bool) -> Option<PathBuf> {
    let key = format!("{}\0{}\0{since}", card.card_id, card.folder_id);
    let id = ChangeSetId::new(format!("card-{}", blake3::hash(key.as_bytes()).to_hex()));
    card.store
        .paths()
        .session_change_file(&card.session_id, &id)
}

/// Where a picture (or another media file) of the card's stored diff is kept: by its folder,
/// commit and path.
fn picture_file(card: &CardInFolder, commit: &str, path: &str) -> Option<PathBuf> {
    let key = format!("{}\0{commit}\0{path}", card.folder_id);
    let name = format!("picture-{}.bin", blake3::hash(key.as_bytes()).to_hex());
    Some(
        card.store
            .paths()
            .session_changes_dir(&card.session_id)?
            .join(name),
    )
}

/// Makes the card's diff in its folder from Git (since its last review when asked and recorded),
/// masks and cuts it as a change set's diff, stores it with the pictures it shows, moves the
/// card's comments in that folder to where their lines now stand, and answers it.
async fn make_card_diff(card: &CardInFolder, since: bool) -> ApiResult<CardDiffResponse> {
    let (diff, since_last_review, from_saved_artifact) = current(card, since, None).await?;
    let files = mask_change_files(diff.files, &mask_secrets).files;
    let mut kept = CardDiffResponse {
        base_sha: diff.base_sha,
        head_sha: diff.head_sha,
        since_last_review,
        from_saved_artifact,
        summary: change_summary(&files),
        files: Vec::new(),
    };
    let unkept = |err: std::io::Error| {
        tracing::error!(error = %err, "a card's diff could not be stored");
        Spec002ApiError::internal("The card's diff could not be kept.")
    };
    let frame = serde_json::to_vec(&kept).map_err(|e| unkept(e.into()))?;
    let room =
        CHANGE_SET_FILE_MAX_BYTES.saturating_sub(u64::try_from(frame.len()).unwrap_or(u64::MAX));
    kept.files = fit_change_files(files, CHANGE_SET_MAX_FILES, room).files;
    let (paths, sid) = (card.store.paths(), &card.session_id);
    // Pictures are kept, and so is every file whose ending names a type the probe knows (a
    // sound, a video, a model, an SVG): the card's media review shows them from `diff/raw`.
    let media = |path: &str| {
        let ext = (Path::new(path).extension()).and_then(OsStr::to_str);
        ext.is_some_and(|e| type_named_by(&e.to_ascii_lowercase()).is_some())
    };
    for file in (kept.files.iter()).filter(|f| f.is_image || media(&f.path)) {
        let base = (file.old_path.as_ref()).unwrap_or(&file.path);
        let base =
            (!matches!(file.status, DiffFileStatus::Added)).then_some((&kept.base_sha, base));
        let head = (!matches!(file.status, DiffFileStatus::Deleted))
            .then_some((&kept.head_sha, &file.path));
        for (commit, path) in base.into_iter().chain(head) {
            let Some(to) = picture_file(card, commit, path) else {
                continue;
            };
            if let Ok(bytes) = file_raw(&card.repo, commit, path).await {
                write_change_file(paths, sid, &to, &bytes)
                    .await
                    .map_err(unkept)?;
            }
        }
    }
    let to = kept_file(card, since_last_review)
        .ok_or_else(|| Spec002ApiError::not_found("This card cannot keep a diff."))?;
    let bytes = serde_json::to_vec(&kept).map_err(|e| unkept(e.into()))?;
    write_change_file(paths, sid, &to, &bytes)
        .await
        .map_err(unkept)?;
    let subject = CommentSubject::Card(&card.card_id);
    let (folder, head) = (card.folder_id.as_str(), kept.head_sha.as_str());
    reanchor_and_store(card.store.db(), sid, subject, folder, &card.repo, head).await?;
    Ok(kept)
}

/// The card's stored diff in its folder (the one since its last review when asked and one is
/// recorded on a card not merged, else the whole one) while it is still the card's: a merged
/// card's spans its merged pair, any other's ends at its branch head (when that can be read) and
/// starts at the review asked for. Read from the store and files only.
async fn stored_diff(card: &CardInFolder, since: bool) -> Option<CardDiffResponse> {
    let commits = card.commits.as_ref();
    let merged = commits.and_then(|c| {
        c.merged_base_sha
            .as_deref()
            .zip(c.merged_head_sha.as_deref())
    });
    let reviewed =
        (commits.and_then(|c| c.reviewed_sha.as_deref())).filter(|_| since && merged.is_none());
    let file = kept_file(card, reviewed.is_some())?;
    let paths = card.store.paths();
    let bytes = read_kept_bytes(paths, &file, CHANGE_SET_FILE_MAX_BYTES).await?;
    let mut diff: CardDiffResponse = serde_json::from_slice(&bytes).ok()?;
    let branch_head =
        || (card.card_branch.as_deref()).and_then(|b| branch_head_readonly(&card.repo, b));
    let current = match merged {
        Some(pair) => pair == (diff.base_sha.as_str(), diff.head_sha.as_str()),
        None => {
            reviewed.is_none_or(|sha| sha == diff.base_sha)
                && branch_head().is_none_or(|head| head == diff.head_sha)
        }
    };
    diff.from_saved_artifact = merged.is_some();
    current.then_some(diff)
}

/// No diff of the card is kept that is still its diff (a card diffed before diffs were kept, or
/// one whose branch moved since): 409 `diff_not_kept`; `POST …/diff` makes it.
fn not_kept() -> Spec002ApiError {
    let why = "This card's diff is not kept yet: it is made with the card's next change.";
    refused("diff", "diff_not_kept", why.to_owned())
}

/// `diff` with the viewed marks of the card's files in its folder.
async fn with_marks(
    card: &CardInFolder,
    mut diff: CardDiffResponse,
) -> ApiResult<CardDiffResponse> {
    let db = card.store.db();
    let marks: HashMap<String, String> = db.card_file_views(&card.card_id, &card.folder_id).await?;
    for file in &mut diff.files {
        file.viewed = marks.get(&file.path).map(String::as_str) == Some(file.patch_hash.as_str());
    }
    Ok(diff)
}

/// The session's card `card_id` and its folder: the query's `folder`, else the card's own,
/// else the session's first. 404 for an unknown session, card or folder; 409 for a folder that
/// is not a Git repository. Starts no process: a route that runs Git asks [`require_git`] next.
async fn find(
    state: &AppState,
    (id, card_id): (String, String),
    folder: Option<String>,
    for_write: bool,
) -> ApiResult<CardInFolder> {
    let (session_id, card_id) = (SessionId::new(id), CardId::new(card_id));
    let (store, session) = if for_write {
        find_session_store_for_write(state, &session_id).await?
    } else {
        let sid = &session_id;
        let found = state
            .workspaces
            .search(&state.db, false, |entry, store| async move {
                let project = Some((&entry.id, entry.name.as_str()));
                Ok(store
                    .db()
                    .get_session(sid, project)
                    .await?
                    .map(|s| (store, s)))
            });
        found
            .await?
            .into_write_result(format!("Session '{session_id}' not found"))?
    };
    let Some(card) = session.cards.iter().find(|c| c.id == card_id).cloned() else {
        return Err(Spec002ApiError::not_found(format!(
            "Card '{card_id}' not found"
        )));
    };
    let folders = session_folders(&store, &session).await?;
    let folder = match folder.or_else(|| card.folder_id.clone()) {
        Some(wanted) => folders.into_iter().find(|f| f.id == wanted),
        None => folders.into_iter().next(),
    };
    let Some(folder) = folder else {
        return Err(Spec002ApiError::not_found(
            "That folder is not a folder of this session.",
        ));
    };
    if !detect_git_repo_readonly(&folder.path) {
        let why = format!("The folder '{}' is not a Git repository.", folder.label);
        return Err(refused("folder", "not_a_git_repository", why));
    }
    Ok(card_in_folder(store, &session, &card, folder))
}

/// Whether the Git on `PATH` is 2.44 or newer (`check-attr --source`, `GIT_NO_LAZY_FETCH`),
/// asked once per daemon on first use: `None` when it is, else the sentence why not.
pub(crate) async fn require_git() -> ApiResult<()> {
    static TOO_OLD: tokio::sync::OnceCell<Option<String>> = tokio::sync::OnceCell::const_new();
    let too_old = TOO_OLD.get_or_init(|| async {
        let mut git = tokio::process::Command::new("git");
        let git = git
            .arg("--version")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let asked = tokio::time::timeout(std::time::Duration::from_secs(10), git.output()).await;
        let said = match asked {
            Ok(Ok(out)) => String::from_utf8_lossy(&out.stdout).into_owned(),
            Ok(Err(_)) | Err(_) => String::new(),
        };
        let version = said.trim().strip_prefix("git version ").unwrap_or_default();
        let parts: Vec<u32> = (version.split(['.', ' ']))
            .map_while(|p| p.parse().ok())
            .collect();
        match parts[..] {
            [major, minor, ..] if (major, minor) >= (2, 44) => None,
            _ if version.is_empty() => {
                Some("Diffs need Git 2.44 or newer, and no Git was found: install Git 2.44 or newer and restart the app.".to_owned())
            }
            _ => Some(format!(
                "Diffs need Git 2.44 or newer; this Git is {version}: update Git to 2.44 or newer and restart the app."
            )),
        }
    });
    match too_old.await {
        Some(why) => Err(refused("git", "git_too_old", why.clone())),
        None => Ok(()),
    }
}

/// The diff from `from` to `head` under a change set's limits; with `keep`, that file keeps its
/// hunks under its own cap.
async fn diff_of(
    repo: &Path,
    from: DiffFrom<'_>,
    head: &str,
    keep: Option<&str>,
) -> ApiResult<CardDiffFiles> {
    let files = match keep {
        Some(path) => card_diff_of_file(repo, from, head, path).await,
        None => card_diff_within(repo, from, head, LIMITS, None).await,
    };
    files.map_err(git_err)
}

/// The card's current diff in its folder, with `since_last_review` and `from_saved_artifact`:
/// the merged pair when the card was merged, else its branch from the commit its last review saw
/// (when asked and recorded), else from its merge base with the session branch. `keep` is the
/// one file asked for, whose hunks are kept.
async fn current(
    card: &CardInFolder,
    since_last_review: bool,
    keep: Option<&str>,
) -> ApiResult<(CardDiffFiles, bool, bool)> {
    let commits = card.commits.as_ref();
    let merged = commits.and_then(|c| {
        c.merged_base_sha
            .as_deref()
            .zip(c.merged_head_sha.as_deref())
    });
    if let Some((base, head)) = merged {
        let files = diff_of(&card.repo, DiffFrom::Commit(base), head, keep).await?;
        return Ok((files, false, true));
    }
    let Some(session_head) = branch_head_readonly(&card.repo, &card.session_branch) else {
        if refs_are_reftable(&card.repo) {
            let why = "This view cannot read a repository that stores its refs as a reftable.";
            return Err(refused("folder", "refs_not_readable", why.to_owned()));
        }
        let why = "No step has worked in this folder yet, so it has no session branch.";
        return Err(refused("folder", "no_session_branch", why.to_owned()));
    };
    let branch = card.card_branch.as_deref();
    let Some(head) = branch.and_then(|b| branch_head_readonly(&card.repo, b)) else {
        return Err(Spec002ApiError::not_found(
            "The card has no branch in this folder: its work has not started, or its branch is \
             gone and no merged diff was recorded for it.",
        ));
    };
    let reviewed = commits.and_then(|c| c.reviewed_sha.as_deref());
    let from = match reviewed.filter(|_| since_last_review) {
        Some(sha) => DiffFrom::Commit(sha),
        None => DiffFrom::MergeBaseWith(&session_head),
    };
    let files = diff_of(&card.repo, from, &head, keep).await?;
    Ok((files, matches!(from, DiffFrom::Commit(_)), false))
}

/// Every diff a client of the card may hold: the whole one, and the one since the last review
/// when a review is recorded and the card is not merged.
async fn current_diffs(card: &CardInFolder) -> ApiResult<Vec<CardDiffFiles>> {
    let (whole, _, saved) = current(card, false, None).await?;
    let mut diffs = vec![whole];
    let reviewed = card
        .commits
        .as_ref()
        .is_some_and(|c| c.reviewed_sha.is_some());
    if reviewed && !saved {
        diffs.push(current(card, true, None).await?.0);
    }
    Ok(diffs)
}

fn read_since(since: Option<&str>) -> ApiResult<bool> {
    match since {
        None => Ok(false),
        Some("last_review") => Ok(true),
        Some(_) => Err(bad(
            "since",
            "bad_since",
            "`since` can only be `last_review`.",
        )),
    }
}

/// `GET …/diff`: the card's stored diff in its folder, with its viewed marks; 409
/// `diff_not_kept` when none is kept that is still the card's.
async fn get_diff(
    State(state): State<AppState>,
    AxumPath(ids): AxumPath<(String, String)>,
    query: Result<Query<DiffQuery>, QueryRejection>,
) -> ApiResult<Json<CardDiffResponse>> {
    let query = read_query(query)?;
    let since = read_since(query.since.as_deref())?;
    let card = find(&state, ids, query.folder, false).await?;
    let diff = stored_diff(&card, since).await.ok_or_else(not_kept)?;
    Ok(Json(with_marks(&card, diff).await?))
}

/// `POST …/diff`: makes the card's diff from Git now and stores it; with `path` and `commit`,
/// answers only that file of the diff on screen with its hunks (stores nothing).
async fn post_diff(
    State(state): State<AppState>,
    AxumPath(ids): AxumPath<(String, String)>,
    query: Result<Query<DiffQuery>, QueryRejection>,
) -> ApiResult<Json<CardDiffResponse>> {
    let query = read_query(query)?;
    let since = read_since(query.since.as_deref())?;
    // One file of the diff on screen: `commit` is that diff's head, checked once it is computed.
    let one = match (query.path.as_deref(), query.commit.as_deref()) {
        (None, _) => None,
        (Some(_), None) => {
            let why = "`commit` is needed with `path`: the head commit of the diff on screen.";
            return Err(bad("commit", "commit_required", why));
        }
        (Some(path), Some(commit)) => Some((safe_path(path)?, commit)),
    };
    let card = find(&state, ids, query.folder, one.is_none()).await?;
    require_git().await?;
    let Some((path, commit)) = one else {
        let diff = make_card_diff(&card, since).await?;
        return Ok(Json(with_marks(&card, diff).await?));
    };
    let (diff, since_last_review, from_saved_artifact) = current(&card, since, Some(path)).await?;
    if commit != diff.head_sha {
        return Err(diff_changed());
    }
    // Found by the path Git gave, then every path and line masked as a stored diff's are, the
    // summary's too (masking keeps the files in their order).
    let Some(at) = diff.files.iter().position(|f| f.path == path) else {
        return Err(not_in_diff(path));
    };
    let files = mask_change_files(diff.files, &mask_secrets).files;
    let summary = change_summary(&files);
    let file = files.into_iter().nth(at).ok_or_else(|| not_in_diff(path))?;
    let shown = file.path.clone();
    let Some(file) = one_file(vec![file], &shown).map_err(git_err)? else {
        return Err(not_in_diff(path));
    };
    let files = vec![file];
    let diff = CardDiffResponse {
        base_sha: diff.base_sha,
        head_sha: diff.head_sha,
        since_last_review,
        from_saved_artifact,
        summary,
        files,
    };
    Ok(Json(with_marks(&card, diff).await?))
}

/// `path` when it is a relative path inside the folder that names one file exactly, else 422,
/// before any Git is asked.
pub(crate) fn safe_path(path: &str) -> ApiResult<&str> {
    if !is_safe_relative_path(path) {
        return Err(bad(
            "path",
            "path_not_safe",
            "The path is not a path inside the folder.",
        ));
    }
    // A path Git listed in a form that is not UTF-8 reads back as U+FFFD and could name another file.
    if path.contains('\u{FFFD}') {
        return Err(bad(
            "path",
            "path_not_exact",
            "The path's name cannot be read exactly.",
        ));
    }
    Ok(path)
}

fn not_in_diff(path: &str) -> Spec002ApiError {
    Spec002ApiError::not_found(format!("'{path}' is not a file of the card's diff."))
}

/// The card's folder, once `commit` is one of the two commits of a diff of the card and `path` a
/// file of that diff: 422 for an unsafe or inexact path, 409 `diff_changed` for another commit,
/// 404 for a path not in the diff. The stored diffs answer first, from the store and files only;
/// the card's diff is made again with Git only when neither holds `commit` (it may be newer).
async fn checked_file(
    state: &AppState,
    ids: (String, String),
    query: &FileQuery,
) -> ApiResult<PathBuf> {
    safe_path(&query.path)?;
    let card = find(state, ids, query.folder.clone(), false).await?;
    require_git().await?;
    let path = query.path.as_str();
    let lists = |files: &[CardDiffFile]| {
        (files.iter()).any(|f| f.path == path || f.old_path.as_deref() == Some(path))
    };
    // The diff since the last review is kept only for a card reviewed and not merged.
    let commits = card.commits.as_ref();
    let since_kept = commits.is_some_and(|c| {
        c.reviewed_sha.is_some() && (c.merged_base_sha.is_none() || c.merged_head_sha.is_none())
    });
    let mut commit_known = false;
    for since in [false, true] {
        if since && !since_kept {
            continue;
        }
        let Some(diff) = stored_diff(&card, since).await else {
            continue;
        };
        if diff.base_sha != query.commit && diff.head_sha != query.commit {
            continue;
        }
        commit_known = true;
        if lists(&diff.files) {
            return Ok(card.repo);
        }
    }
    if commit_known {
        return Err(not_in_diff(path));
    }
    for diff in current_diffs(&card).await? {
        if diff.base_sha != query.commit && diff.head_sha != query.commit {
            continue;
        }
        commit_known = true;
        if lists(&diff.files) {
            return Ok(card.repo);
        }
    }
    if commit_known {
        return Err(not_in_diff(path));
    }
    Err(diff_changed())
}

/// `POST …/diff/lines`: a window of a file's lines at a commit of the diff on screen, read from
/// Git and masked as one text, as a stored diff's hunk is (a key block's body included).
async fn post_lines(
    State(state): State<AppState>,
    AxumPath(ids): AxumPath<(String, String)>,
    query: Result<Query<FileQuery>, QueryRejection>,
) -> ApiResult<Json<DiffLinesResponse>> {
    let query = read_query(query)?;
    let start = query.start.filter(|s| *s > 0);
    let Some(start) = start else {
        return Err(bad("start", "bad_start", "Lines are counted from 1."));
    };
    let repo = checked_file(&state, ids, &query).await?;
    let count = query.count.unwrap_or(MAX_WINDOW_LINES);
    let lines = file_lines(
        &repo,
        &query.commit,
        &query.path,
        (start, count),
        &mask_secrets,
    );
    let mut lines = lines.await.map_err(git_err)?;
    mask_lines(&mut lines.lines, &mask_secrets);
    Ok(Json(lines))
}

/// The file name a download of `path` is offered under: its last part, with any character other
/// than an ASCII letter, a digit, `.`, `-` or `_` replaced.
fn raw_download_name(path: &str) -> String {
    let base = Path::new(path)
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or("file");
    let safe: String = base
        .chars()
        .map(|c| match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '.' | '-' | '_' => c,
            _ => '_',
        })
        .collect();
    if safe.trim_matches('.').is_empty() {
        "file".to_owned()
    } else {
        safe
    }
}

/// `GET …/diff/raw`: a picture (or another media file) of the card's stored diff, as stored with
/// it: `commit` is one of the two commits of a stored diff of the card (else 409 `diff_changed`)
/// and `path` a file of that diff (else 404). Its type comes from its bytes, never its name; a
/// type that is not passive is served as a download.
async fn get_raw(
    State(state): State<AppState>,
    AxumPath(ids): AxumPath<(String, String)>,
    query: Result<Query<FileQuery>, QueryRejection>,
) -> ApiResult<Response> {
    let query = read_query(query)?;
    let path = safe_path(&query.path)?;
    let card = find(&state, ids, query.folder.clone(), false).await?;
    let (mut commit_known, mut listed) = (false, false);
    for since in [false, true] {
        let Some(diff) = stored_diff(&card, since).await else {
            continue;
        };
        if diff.base_sha != query.commit && diff.head_sha != query.commit {
            continue;
        }
        commit_known = true;
        listed |=
            (diff.files.iter()).any(|f| f.path == path || f.old_path.as_deref() == Some(path));
    }
    if !commit_known {
        return Err(diff_changed());
    }
    if !listed {
        return Err(not_in_diff(path));
    }
    let file = picture_file(&card, &query.commit, path);
    let kept = match file {
        Some(file) => read_kept_bytes(card.store.paths(), &file, MAX_RAW_FILE_BYTES).await,
        None => None,
    };
    let Some(bytes) = kept else {
        return Err(Spec002ApiError::not_found(format!(
            "'{path}' is not a picture kept with the card's diff."
        )));
    };
    let content_type = probe_file_type(&bytes).map_or("application/octet-stream", |p| p.mime);
    let mut response = bytes.into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if passive_mime(content_type).is_none() {
        let name = raw_download_name(path);
        let disposition = HeaderValue::from_str(&format!("attachment; filename=\"{name}\""))
            .unwrap_or(HeaderValue::from_static("attachment"));
        headers.insert(header::CONTENT_DISPOSITION, disposition);
    }
    Ok(response)
}

/// Sets and clears viewed marks in one transaction; each file must be a file of a current diff
/// of the card with the `patch_hash` sent, else 409 `diff_changed` and nothing is written.
async fn put_viewed_files(
    State(state): State<AppState>,
    AxumPath(ids): AxumPath<(String, String)>,
    query: Result<Query<DiffQuery>, QueryRejection>,
    Json(request): Json<UpdateViewedFilesRequest>,
) -> ApiResult<StatusCode> {
    let card = find(&state, ids, read_query(query)?.folder, true).await?;
    require_git().await?;
    let diffs = current_diffs(&card).await?;
    let listed = |path: &str, hash: &str| {
        (diffs.iter().flat_map(|d| &d.files))
            .any(|f| f.path == path && f.patch_hash.as_str() == hash)
    };
    if !(request.files.iter()).all(|f| listed(&f.path, f.patch_hash.as_str())) {
        return Err(diff_changed());
    }
    let db = card.store.db();
    db.set_card_file_views(
        &card.session_id,
        &card.card_id,
        &card.folder_id,
        &request.files,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
