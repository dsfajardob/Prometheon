//! Documents of record in Git (DOCUMENTS-03): the facts the pure planner
//! (`flow_engine::plan_document_sync`) needs about a linked folder, committing documents onto a
//! session branch, and the documents a card merge changed (for copying them back into the
//! session).
//!
//! Nothing here writes the user's checkout, index, branches or Git config. Documents are
//! committed in a throwaway worktree inside the repository's Git directory, detached at the
//! session branch's head; the branch then moves with a compare-and-swap `update-ref`. A file is
//! never written through a symbolic link.

use std::{
    collections::BTreeMap,
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
};

use flow_contracts::{
    ContractError, ContractResult, ProjectDocumentsSettings, is_safe_relative_path,
};
use flow_engine::{DocumentFileFacts, document_target_path};

use crate::delivery::{
    GitOut, common_dir, git, git_paths, git_raw, git_raw_env, missing_identity, nul_paths,
    require_head,
};

/// Content hash of a document, the same for the session's copy and the folder's.
fn content_hash(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

fn literal() -> [(&'static str, Option<&'static OsStr>); 1] {
    [("GIT_LITERAL_PATHSPECS", Some(OsStr::new("1")))]
}

/// The first symbolic link on the way from `root` to `relative`, the last part included.
async fn first_link(root: &Path, relative: &str) -> io::Result<Option<PathBuf>> {
    let mut at = root.to_path_buf();
    for part in Path::new(relative).components() {
        at.push(part);
        match tokio::fs::symlink_metadata(&at).await {
            Ok(meta) if meta.file_type().is_symlink() => return Ok(Some(at)),
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err),
        }
    }
    Ok(None)
}

/// Where `target` (under `root`, with the link `link` on its way) really is, as an absolute
/// path: under `root` as given when it stays inside, else where it leads. A link that leads
/// nowhere gives its own target made absolute.
async fn link_destination(root: &Path, link: &Path, target: &Path) -> io::Result<PathBuf> {
    if let Ok(resolved) = tokio::fs::canonicalize(target).await {
        let canonical_root = tokio::fs::canonicalize(root).await?;
        return Ok(match resolved.strip_prefix(&canonical_root) {
            Ok(rest) => root.join(rest),
            Err(_) => resolved,
        });
    }
    let raw = tokio::fs::read_link(link).await?;
    Ok(if raw.is_absolute() {
        raw
    } else {
        link.parent().unwrap_or(root).join(raw)
    })
}

fn unsafe_path(path: &str) -> ContractError {
    ContractError::InvalidInput(format!(
        "document path `{path}` must be a relative path inside the folder"
    ))
}

/// What `folder` (a checkout of a Git repository) holds at the place of each session document
/// (`documents`: path as declared to content), for `flow_engine::plan_document_sync`: content
/// hashes, uncommitted changes (staged, unstaged or untracked), whether Git ignores the target,
/// and where a symbolic link on the way leads. Reads only; a target behind a link is neither
/// read nor asked of Git.
///
/// # Errors
/// A document path that leaves the folder, or Git or the file system failing.
pub async fn probe_documents(
    folder: &Path,
    settings: &ProjectDocumentsSettings,
    documents: &BTreeMap<String, Vec<u8>>,
) -> ContractResult<Vec<DocumentFileFacts>> {
    let mut facts = Vec::new();
    let mut plain: Vec<(usize, String)> = Vec::new();
    for (document, content) in documents {
        let target = document_target_path(settings, document);
        if !is_safe_relative_path(&target) {
            return Err(unsafe_path(&target));
        }
        let mut fact = DocumentFileFacts {
            path: document.clone(),
            session_hash: Some(content_hash(content)),
            ..DocumentFileFacts::default()
        };
        let at = folder.join(&target);
        if let Some(link) = first_link(folder, &target).await? {
            fact.symlink_target = Some(link_destination(folder, &link, &at).await?);
        } else {
            let is_file = tokio::fs::symlink_metadata(&at)
                .await
                .is_ok_and(|meta| meta.is_file());
            if is_file {
                fact.repo_hash = Some(content_hash(&tokio::fs::read(&at).await?));
            }
            plain.push((facts.len(), target));
        }
        facts.push(fact);
    }
    if plain.is_empty() {
        return Ok(facts);
    }
    let paths: Vec<&str> = plain.iter().map(|(_, target)| target.as_str()).collect();
    let mut dirty = Vec::new();
    // A repository without commits has no HEAD: everything in it is untracked.
    if git_raw(folder, ["rev-parse", "--verify", "--quiet", "HEAD"])
        .await?
        .code
        == Some(0)
    {
        let diff = [
            "--no-optional-locks",
            "diff",
            "--name-only",
            "-z",
            "--relative",
        ];
        dirty.extend(
            git_paths_literal(folder, &[&diff[..], &["HEAD", "--"], &paths].concat()).await?,
        );
    }
    let others = ["ls-files", "-z", "--others", "--exclude-standard", "--"];
    dirty.extend(git_paths_literal(folder, &[&others[..], &paths].concat()).await?);
    let ignored = ignored_paths(folder, &paths).await?;
    for (index, target) in plain {
        if let Some(fact) = facts.get_mut(index) {
            fact.dirty = dirty.contains(&target);
            fact.ignored = ignored.contains(&target);
        }
    }
    Ok(facts)
}

async fn git_paths_literal(cwd: &Path, args: &[&str]) -> ContractResult<Vec<String>> {
    let out = git_raw_env(cwd, args, &literal()).await?;
    if out.code != Some(0) {
        return Err(ContractError::Git(format!(
            "git in '{}' failed: {}",
            cwd.display(),
            out.stderr
        )));
    }
    Ok(nul_paths(&out.stdout).collect())
}

/// Those of `paths` (relative to `cwd`) that Git ignores; tracked files are never ignored.
/// One path per call: `check-ignore` quotes unusual names unless it reads them from stdin.
pub(crate) async fn ignored_paths(cwd: &Path, paths: &[&str]) -> ContractResult<Vec<String>> {
    let mut ignored = Vec::new();
    for path in paths {
        let out = git_raw(cwd, ["check-ignore", "-q", "--", path]).await?;
        match out.code {
            Some(0) => ignored.push((*path).to_owned()),
            Some(1) => {}
            _ => {
                return Err(ContractError::Git(format!(
                    "git check-ignore in '{}' failed: {}",
                    cwd.display(),
                    out.stderr
                )));
            }
        }
    }
    Ok(ignored)
}

/// Of the `declared` documents (as `flow_contracts::documents_of_record_paths` gives them),
/// those whose place in `repo` (see `flow_engine::document_target_path`) `merge_commit` changed
/// against its first parent: the documents a card merge brings back into the session.
///
/// # Errors
/// A commit that is not one, has no parent, or Git failing.
pub async fn extract_changed_documents(
    repo: &Path,
    merge_commit: &str,
    settings: &ProjectDocumentsSettings,
    declared: &[String],
) -> ContractResult<Vec<String>> {
    if merge_commit.starts_with('-') {
        return Err(ContractError::InvalidInput(format!(
            "'{merge_commit}' is not a commit"
        )));
    }
    let first_parent = format!("{merge_commit}^1");
    let changed = git_paths(
        repo,
        &[
            "diff",
            "--name-only",
            "-z",
            "--no-renames",
            "--relative",
            &first_parent,
            merge_commit,
            "--",
        ],
    )
    .await?;
    Ok(declared
        .iter()
        .filter(|document| changed.contains(&document_target_path(settings, document)))
        .cloned()
        .collect())
}

/// Removes the documents worktree at `dest` and anything left in it.
async fn discard_worktree(repo: &Path, dest: &Path) {
    let remove = [
        OsStr::new("worktree"),
        OsStr::new("remove"),
        OsStr::new("--force"),
    ];
    let _ = git_raw(
        repo,
        [&remove[..], &[OsStr::new("--"), dest.as_os_str()]].concat(),
    )
    .await;
    if tokio::fs::try_exists(dest).await.unwrap_or(false) {
        let _ = tokio::fs::remove_dir_all(dest).await;
    }
    let _ = git_raw(repo, ["worktree", "prune"]).await;
}

/// `DeliveryDriver::commit_documents_to_session_branch` for the Git driver; the caller holds
/// the repository's lock and has checked `session_ref` is a plain app branch.
pub(crate) async fn commit_documents(
    repo: &Path,
    session_ref: &str,
    documents: &BTreeMap<String, Vec<u8>>,
    message: &str,
) -> ContractResult<Option<String>> {
    for path in documents.keys() {
        let into_git = Path::new(path)
            .components()
            .any(|part| part.as_os_str().eq_ignore_ascii_case(".git"));
        if !is_safe_relative_path(path) || into_git {
            return Err(unsafe_path(path));
        }
    }
    let previous = require_head(repo, session_ref).await?;
    let dest = common_dir(repo).await?.join("prometheon-documents");
    // A daemon that stopped midway may have left one behind.
    discard_worktree(repo, &dest).await;
    let add = [
        OsStr::new("worktree"),
        OsStr::new("add"),
        OsStr::new("--detach"),
    ];
    let place = [
        OsStr::new("--"),
        dest.as_os_str(),
        OsStr::new(previous.as_str()),
    ];
    git(repo, [&add[..], &place[..]].concat()).await?;
    // A refused commit leaves HEAD where it was; removing the worktree drops what was written.
    let made = commit_in(repo, &dest, documents, message).await;
    discard_worktree(repo, &dest).await;
    let Some(commit) = made? else {
        return Ok(None);
    };
    git(
        repo,
        ["update-ref", "--no-deref", session_ref, &commit, &previous],
    )
    .await?;
    Ok(Some(commit))
}

async fn commit_in(
    repo: &Path,
    dest: &Path,
    documents: &BTreeMap<String, Vec<u8>>,
    message: &str,
) -> ContractResult<Option<String>> {
    let mut written: Vec<&str> = Vec::new();
    for (path, content) in documents {
        let at = dest.join(path);
        match first_link(dest, path).await? {
            // The document itself is a link: replace it, never write through it.
            Some(link) if link == at => tokio::fs::remove_file(&at).await?,
            // A folder on the way is a link: skip the document.
            Some(_) => continue,
            None => {}
        }
        if let Some(parent) = at.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        tokio::fs::write(&at, content).await?;
        written.push(path);
    }
    if written.is_empty() {
        return Ok(None);
    }
    git_paths_literal(dest, &[&["add", "-A", "--"][..], &written].concat()).await?;
    if git_raw(dest, ["diff", "--cached", "--quiet"]).await?.code == Some(0) {
        return Ok(None);
    }
    // `useConfigOnly` (a flag, never a config write): no identity made up from the host name.
    let message = format!("--message={message}");
    let out = git_raw(
        dest,
        ["-c", "user.useConfigOnly=true", "commit", "-q", &message],
    )
    .await?;
    if out.code != Some(0) {
        return Err(commit_refused(repo, &out));
    }
    Ok(Some(git(dest, ["rev-parse", "HEAD"]).await?))
}

fn commit_refused(repo: &Path, out: &GitOut) -> ContractError {
    if let Some(err) = missing_identity(repo, &out.stderr) {
        return err;
    }
    if out.stderr.contains("failed to sign") {
        return ContractError::GitSigningBlocked {
            reason: out.stderr.clone(),
        };
    }
    ContractError::GitHookRejected {
        hook: "pre-commit or commit-msg".to_owned(),
        output: [out.stderr.as_str(), out.stdout.as_str()]
            .join("\n")
            .trim()
            .to_owned(),
    }
}
