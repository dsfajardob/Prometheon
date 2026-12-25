#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! A card's diff for the review screen (DIFF-03): the files of its diff in one linked folder,
//! a window of a file's lines, a file's raw bytes, and the files the user marked viewed. The
//! GETs read the store read-only and run only the read-only Git functions of
//! [`flow_git_cas::diff`]; branch heads are read from the repository's files. Only
//! `PUT viewed-files` writes, and only the marks. The diff route with `path` and `commit`
//! answers that one file of the diff on screen with its hunks, large or generated (DIFF-05B).

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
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
    routing::{get, put},
};
use flow_contracts::{
    CardDiffResponse, CardFolderCommits, CardId, ContractError, DiffFileStat, DiffLinesResponse,
    DiffSummary, FieldValidationError, LinkedFolder, ReviewComment, ReviewCommentAnchorStatus,
    ReviewCommentSide, Session, SessionCard, SessionId, UpdateViewedFilesRequest, card_branch_name,
    is_safe_relative_path, session_branch_name,
};
use flow_engine::{asset_probe::probe_file_type, passive_mime};
use flow_git_cas::{
    CardDiffFiles, DiffFrom, MAX_WINDOW_LINES, card_diff,
    diff::{MISSING_AT_COMMIT_SUFFIX, card_diff_of_file, one_file},
    file_lines, file_raw, git_raw_below,
};
use serde::Deserialize;

use crate::{
    delivery_routes::refused,
    error::{DaemonError, Spec002ApiError},
    folder_probe::{branch_head_readonly, detect_git_repo_readonly, refs_are_reftable},
    routes::AppState,
    session_driver::session_folders,
    sessions_routes::find_session_store_for_write,
    workspace_stores::WorkspaceStore,
};

type ApiResult<T> = Result<T, Spec002ApiError>;

pub fn diff_router() -> Router<AppState> {
    Router::new()
        .route("/sessions/{id}/cards/{card_id}/diff", get(get_diff))
        .route("/sessions/{id}/cards/{card_id}/diff/lines", get(get_lines))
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
fn read_query<T>(query: Result<Query<T>, QueryRejection>) -> ApiResult<T> {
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
fn git_err(err: ContractError) -> Spec002ApiError {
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
            tracing::error!(error = %other, "card diff git operation failed");
            Spec002ApiError::internal("Git could not read the card's diff.")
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

/// The card's first folder of `session` that currently has a non-empty diff, falling back to
/// `card.folder_id` or the session's first folder when no folder has a diff yet.
pub(crate) async fn default_comment_folder_id(
    store: &Arc<WorkspaceStore>,
    session: &Session,
    card: &SessionCard,
) -> ApiResult<String> {
    let folders = session_folders(store, session).await?;
    let mut candidates = Vec::with_capacity(folders.len());
    if let Some(preferred) = card.folder_id.as_deref()
        && let Some(folder) = folders.iter().find(|f| f.id == preferred)
    {
        candidates.push(folder.clone());
    }
    for folder in &folders {
        if card.folder_id.as_deref() != Some(folder.id.as_str()) {
            candidates.push(folder.clone());
        }
    }
    if require_git().await.is_ok() {
        for folder in &candidates {
            if !detect_git_repo_readonly(&folder.path) {
                continue;
            }
            let cif = card_in_folder(Arc::clone(store), session, card, folder.clone());
            if let Ok((diff, _, _)) = current(&cif, false, None).await
                && !diff.files.is_empty()
            {
                return Ok(cif.folder_id);
            }
        }
    }
    candidates
        .into_iter()
        .next()
        .map(|f| f.id)
        .ok_or_else(|| Spec002ApiError::not_found("This session has no folder."))
}

/// Checks whether `path` is a blob at `commit` via Git tree metadata only (never reads file
/// bytes or decodes UTF-8 lines).
async fn blob_exists_at_commit(repo: &Path, commit: &str, path: &str) -> bool {
    if safe_path(path).is_err()
        || !(matches!(commit.len(), 40 | 64) && commit.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return false;
    }
    let args = [
        "-c",
        "core.fsmonitor=false",
        "-c",
        "protocol.allow=never",
        "--literal-pathspecs",
        "ls-tree",
        "-z",
        commit,
        "--",
        path,
    ];
    let Ok(out) = git_raw_below(repo, args, None).await else {
        return false;
    };
    if out.code != Some(0) {
        return false;
    }
    let record = out.stdout.split('\0').next().unwrap_or_default();
    let Some((meta, entry_path)) = record.split_once('\t') else {
        return false;
    };
    entry_path == path && meta.split_whitespace().nth(1) == Some("blob")
}

/// Re-anchors a card's inline review comments against the head of the card's branch (or its
/// recorded merged head) in each comment's folder, reading only Git objects and writing nothing.
/// Media-anchored comments skip UTF-8 line loading and check only whether their path still exists
/// as a blob at the branch head (marking deleted paths [`ReviewCommentAnchorStatus::LineChanged`]).
pub(crate) async fn reanchor_card_comments(
    store: &WorkspaceStore,
    session: &Session,
    card: &SessionCard,
    comments: &[ReviewComment],
) -> Result<Vec<ReviewComment>, DaemonError> {
    if !comments.iter().any(|c| c.side == ReviewCommentSide::New) {
        return Ok(comments.to_vec());
    }
    let folders = session_folders(store, session).await?;
    let mut text_paths_by_folder: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut media_paths_by_folder: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut folder_ids: BTreeSet<&str> = BTreeSet::new();
    for comment in comments {
        if comment.side == ReviewCommentSide::New {
            folder_ids.insert(comment.folder_id.as_str());
            if comment.media_anchor.is_some() {
                media_paths_by_folder
                    .entry(comment.folder_id.as_str())
                    .or_default()
                    .insert(comment.path.as_str());
            } else {
                text_paths_by_folder
                    .entry(comment.folder_id.as_str())
                    .or_default()
                    .insert(comment.path.as_str());
            }
        }
    }
    let card_branch = card_branch_name(&session.id, &card.code);
    let mut files_by_folder: BTreeMap<&str, BTreeMap<String, Vec<String>>> = BTreeMap::new();
    let mut media_present_by_folder: BTreeMap<&str, BTreeMap<String, bool>> = BTreeMap::new();
    for folder_id in folder_ids {
        let Some(folder) = folders.iter().find(|f| f.id == folder_id) else {
            continue;
        };
        if !detect_git_repo_readonly(&folder.path) {
            continue;
        }
        let commits = (card.folder_commits.iter().flatten()).find(|c| c.folder_id == folder.id);
        let head = commits
            .and_then(|c| {
                c.merged_base_sha
                    .as_deref()
                    .zip(c.merged_head_sha.as_deref())
            })
            .map(|(_, head)| head.to_owned())
            .or_else(|| {
                card_branch
                    .as_deref()
                    .and_then(|b| branch_head_readonly(&folder.path, b))
            });
        let Some(head) = head else {
            continue;
        };
        if let Some(paths) = text_paths_by_folder.get(folder_id) {
            let mut files = BTreeMap::new();
            for path in paths {
                if safe_path(path).is_err() {
                    continue;
                }
                if let Ok(bytes) = file_raw(&folder.path, &head, path).await {
                    let lines = String::from_utf8_lossy(&bytes)
                        .split_terminator('\n')
                        .map(str::to_owned)
                        .collect();
                    files.insert((*path).to_owned(), lines);
                }
            }
            files_by_folder.insert(folder_id, files);
        }
        if let Some(paths) = media_paths_by_folder.get(folder_id) {
            let mut present = BTreeMap::new();
            for path in paths {
                let exists = blob_exists_at_commit(&folder.path, &head, path).await;
                present.insert((*path).to_owned(), exists);
            }
            media_present_by_folder.insert(folder_id, present);
        }
    }
    let empty = BTreeMap::new();
    let mut reanchored = Vec::with_capacity(comments.len());
    for comment in comments {
        if comment.media_anchor.is_some() {
            let mut out = comment.clone();
            if comment.side == ReviewCommentSide::New
                && let Some(present) = media_present_by_folder.get(comment.folder_id.as_str())
                && present.get(&comment.path).copied() != Some(true)
            {
                out.anchor_status = ReviewCommentAnchorStatus::LineChanged;
            }
            reanchored.push(out);
            continue;
        }
        let files = files_by_folder
            .get(comment.folder_id.as_str())
            .unwrap_or(&empty);
        reanchored.extend(flow_engine::review_comments::reanchor_comments(
            std::slice::from_ref(comment),
            files,
        ));
    }
    Ok(reanchored)
}

/// The session's card `card_id` and its folder: the query's `folder`, else the card's own,
/// else the session's first. 404 for an unknown session, card or folder before any Git is read;
/// 409 for a folder that is not a Git repository or a Git older than 2.44.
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
    require_git().await?;
    Ok(card_in_folder(store, &session, &card, folder))
}

/// Whether the Git on `PATH` is 2.44 or newer (`check-attr --source`, `GIT_NO_LAZY_FETCH`),
/// asked once per daemon on first use: `None` when it is, else the sentence why not.
async fn require_git() -> ApiResult<()> {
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
                Some("Card diffs need Git 2.44 or newer, and no Git was found: install Git 2.44 or newer and restart the app.".to_owned())
            }
            _ => Some(format!(
                "Card diffs need Git 2.44 or newer; this Git is {version}: update Git to 2.44 or newer and restart the app."
            )),
        }
    });
    match too_old.await {
        Some(why) => Err(refused("git", "git_too_old", why.clone())),
        None => Ok(()),
    }
}

/// The diff from `from` to `head`; with `keep`, that file keeps its hunks under its own cap.
async fn diff_of(
    repo: &Path,
    from: DiffFrom<'_>,
    head: &str,
    keep: Option<&str>,
) -> ApiResult<CardDiffFiles> {
    let files = match keep {
        Some(path) => card_diff_of_file(repo, from, head, path).await,
        None => card_diff(repo, from, head).await,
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

async fn get_diff(
    State(state): State<AppState>,
    AxumPath(ids): AxumPath<(String, String)>,
    query: Result<Query<DiffQuery>, QueryRejection>,
) -> ApiResult<Json<CardDiffResponse>> {
    let query = read_query(query)?;
    let since_last_review = match query.since.as_deref() {
        None => false,
        Some("last_review") => true,
        Some(_) => {
            return Err(bad(
                "since",
                "bad_since",
                "`since` can only be `last_review`.",
            ));
        }
    };
    // One file of the diff on screen: `commit` is that diff's head, checked once it is computed.
    let one = match (query.path.as_deref(), query.commit.as_deref()) {
        (None, _) => None,
        (Some(_), None) => {
            let why = "`commit` is needed with `path`: the head commit of the diff on screen.";
            return Err(bad("commit", "commit_required", why));
        }
        (Some(path), Some(commit)) => Some((safe_path(path)?, commit)),
    };
    let card = find(&state, ids, query.folder, false).await?;
    let keep = one.map(|(path, _)| path);
    let (diff, since_last_review, from_saved_artifact) =
        current(&card, since_last_review, keep).await?;
    if one.is_some_and(|(_, commit)| commit != diff.head_sha) {
        return Err(diff_changed());
    }
    let marks: HashMap<String, String> = (card.store.db())
        .card_file_views(&card.card_id, &card.folder_id)
        .await?;
    let mut files = diff.files;
    for file in &mut files {
        file.viewed = marks.get(&file.path).map(String::as_str) == Some(file.patch_hash.as_str());
    }
    let summary = DiffSummary {
        files: (files.iter())
            .map(|f| DiffFileStat {
                path: f.path.clone(),
                status: f.status,
                insertions: f.insertions,
                deletions: f.deletions,
            })
            .collect(),
        insertions: files.iter().fold(0, |n, f| n.saturating_add(f.insertions)),
        deletions: files.iter().fold(0, |n, f| n.saturating_add(f.deletions)),
    };
    if let Some(path) = keep {
        let Some(file) = one_file(files, path).map_err(git_err)? else {
            return Err(not_in_diff(path));
        };
        files = vec![file];
    }
    Ok(Json(CardDiffResponse {
        base_sha: diff.base_sha,
        head_sha: diff.head_sha,
        since_last_review,
        from_saved_artifact,
        summary,
        files,
    }))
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

/// The card and its folder, once `commit` is one of the two commits of a current diff of the
/// card and `path` a file of that diff: 422 for an unsafe or inexact path, 409 `diff_changed`
/// for another commit, 404 for a path not in the diff.
async fn checked_file(
    state: &AppState,
    ids: (String, String),
    query: &FileQuery,
) -> ApiResult<PathBuf> {
    safe_path(&query.path)?;
    let card = find(state, ids, query.folder.clone(), false).await?;
    let mut commit_known = false;
    for diff in current_diffs(&card).await? {
        if diff.base_sha != query.commit && diff.head_sha != query.commit {
            continue;
        }
        commit_known = true;
        let path = Some(query.path.as_str());
        if diff
            .files
            .iter()
            .any(|f| path == Some(&f.path) || path == f.old_path.as_deref())
        {
            return Ok(card.repo);
        }
    }
    if commit_known {
        return Err(not_in_diff(&query.path));
    }
    Err(diff_changed())
}

async fn get_lines(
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
    let lines = file_lines(&repo, &query.commit, &query.path, start, count).await;
    Ok(Json(lines.map_err(git_err)?))
}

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

async fn get_raw(
    State(state): State<AppState>,
    AxumPath(ids): AxumPath<(String, String)>,
    query: Result<Query<FileQuery>, QueryRejection>,
) -> ApiResult<Response> {
    let query = read_query(query)?;
    let repo = checked_file(&state, ids, &query).await?;
    let bytes = file_raw(&repo, &query.commit, &query.path)
        .await
        .map_err(git_err)?;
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
        let name = raw_download_name(&query.path);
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
