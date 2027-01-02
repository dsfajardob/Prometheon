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
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
};

use flow_contracts::{
    ContractError, ContractResult, ProjectDocumentsSettings, is_safe_relative_path,
};
use flow_engine::{DocumentFileFacts, document_target_path};

use crate::{
    delivery::{busy, common_dir, missing_identity, require_head, worktree_branches},
    git_cmd::{GitOut, git, git_bytes, git_raw, git_raw_env, git_with_hooks, nul_paths},
    identity::IdentityEnv,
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
/// hashes, uncommitted changes (any `git status` entry), whether Git ignores the target, and
/// where a symbolic link on the way leads. A target that is itself a link is asked of Git as the
/// link; one below a linked folder is never read nor asked of Git and counts as dirty, so it is
/// skipped. Reads only.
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
            if link == at {
                plain.push((facts.len(), target));
            } else {
                fact.dirty = true;
            }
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
    let status = [
        "--no-optional-locks",
        "status",
        "--porcelain",
        "-z",
        "--untracked-files=all",
        "--no-renames",
        "--",
    ];
    let out = git_bytes(folder, [&status[..], &paths].concat(), &literal()).await?;
    if out.code != Some(0) {
        return Err(ContractError::Git(format!(
            "git status in '{}' failed: {}",
            folder.display(),
            out.stderr
        )));
    }
    // Entries are `XY <path>`, relative to the repository's root whatever `status.relativePaths`
    // says: strip the folder's own place in the repository (a workspace may be a subfolder).
    let prefix = git(folder, ["rev-parse", "--show-prefix"]).await?;
    let dirty: HashSet<String> = out
        .stdout
        .split(|byte| *byte == 0)
        .filter_map(|entry| entry.get(3..))
        .map(|path| String::from_utf8_lossy(path).into_owned())
        .filter_map(|path| path.strip_prefix(prefix.as_str()).map(str::to_owned))
        .collect();
    let mut ignored: HashSet<String> = ignored_paths(folder, &paths).await?.into_iter().collect();
    // `ls-files` lists only files on disk: a document not written yet, going to an ignored
    // place, must block the delivery too. Few documents, so one check each.
    for path in &paths {
        let on_disk = tokio::fs::symlink_metadata(folder.join(path)).await.is_ok();
        if !on_disk && ignored_missing(folder, path).await? {
            ignored.insert((*path).to_owned());
        }
    }
    for (index, target) in plain {
        if let Some(fact) = facts.get_mut(index) {
            fact.dirty = dirty.contains(&target);
            fact.ignored = ignored.contains(&target);
        }
    }
    Ok(facts)
}

/// Whether Git ignores `path` (relative to `cwd`), which need not exist.
async fn ignored_missing(cwd: &Path, path: &str) -> ContractResult<bool> {
    let out = git_raw(cwd, ["check-ignore", "-q", "--", path]).await?;
    match out.code {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(ContractError::Git(format!(
            "git check-ignore in '{}' failed: {}",
            cwd.display(),
            out.stderr
        ))),
    }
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

/// Those of `paths` (relative to `cwd`) that are ignored files on disk; tracked files are
/// never ignored.
pub(crate) async fn ignored_paths(cwd: &Path, paths: &[&str]) -> ContractResult<Vec<String>> {
    let args = [
        "ls-files",
        "-z",
        "--others",
        "--ignored",
        "--exclude-standard",
        "--",
    ];
    git_paths_literal(cwd, &[&args[..], paths].concat()).await
}

/// Of the `declared` documents (as `flow_contracts::documents_of_record_paths` gives them),
/// those whose place in `repo` (see `flow_engine::document_target_path`) `merge_commit` changed
/// against its first parent, with their content in `merge_commit` (`None`: deleted): the
/// documents a card merge brings back into the session.
///
/// # Errors
/// A commit that is not one, has no parent, or Git failing.
pub async fn extract_changed_documents(
    repo: &Path,
    merge_commit: &str,
    settings: &ProjectDocumentsSettings,
    declared: &[String],
) -> ContractResult<Vec<(String, Option<Vec<u8>>)>> {
    if merge_commit.starts_with('-') {
        return Err(ContractError::InvalidInput(format!(
            "'{merge_commit}' is not a commit"
        )));
    }
    let first_parent = format!("{merge_commit}^1");
    let listing = git(
        repo,
        [
            "diff",
            "--name-status",
            "-z",
            "--no-renames",
            "--relative",
            &first_parent,
            merge_commit,
            "--",
        ],
    )
    .await?;
    // `<status>\0<path>\0` pairs, indexed once for O(F + D) lookup.
    let mut status_by_path: HashMap<&str, &str> = HashMap::new();
    let mut fields = listing.split('\0');
    while let (Some(status), Some(path)) = (fields.next(), fields.next()) {
        if !path.is_empty() {
            status_by_path.insert(path, status.trim());
        }
    }
    let mut changed = Vec::new();
    for document in declared {
        let target = document_target_path(settings, document);
        let Some(&status) = status_by_path.get(target.as_str()) else {
            continue;
        };
        if status == "D" {
            changed.push((document.clone(), None));
            continue;
        }
        let blob = format!("{merge_commit}:./{target}");
        let out = git_bytes(repo, ["cat-file", "blob", blob.as_str()], &[]).await?;
        if out.code != Some(0) {
            return Err(ContractError::Git(format!(
                "git cat-file of '{target}' in '{}' failed: {}",
                repo.display(),
                out.stderr
            )));
        }
        changed.push((document.clone(), Some(out.stdout)));
    }
    Ok(changed)
}

/// Removes the documents worktree at `dest` and anything left in it.
async fn discard_worktree(repo: &Path, dest: &Path) {
    // A `worktree add` killed partway leaves it locked; `--force` twice removes a locked one.
    let _ = git_raw(
        repo,
        [
            OsStr::new("worktree"),
            OsStr::new("unlock"),
            OsStr::new("--"),
            dest.as_os_str(),
        ],
    )
    .await;
    let remove = [
        OsStr::new("worktree"),
        OsStr::new("remove"),
        OsStr::new("--force"),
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

/// Removes the documents worktree when the call ends early (dropped, or a panic).
struct WorktreeGuard {
    repo: PathBuf,
    dest: Option<PathBuf>,
}

impl Drop for WorktreeGuard {
    fn drop(&mut self) {
        let Some(dest) = self.dest.take() else {
            return;
        };
        let repo = self.repo.clone();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move { discard_worktree(&repo, &dest).await });
        }
    }
}

const WORKTREE_PREFIX: &str = "prometheon-documents-";

/// Discards the documents worktrees a process that is no longer running left behind (a crash,
/// or a drop with no runtime to clean up); the caller holds the repository's lock. Worktrees
/// of this process and of running ones are left alone.
async fn sweep_leftover_worktrees(repo: &Path, common: &Path) {
    let mut names = BTreeSet::new();
    for dir in [common.to_path_buf(), common.join("worktrees")] {
        let Ok(mut entries) = tokio::fs::read_dir(&dir).await else {
            continue;
        };
        while let Ok(Some(entry)) = entries.next_entry().await {
            if let Some(name) = entry.file_name().to_str() {
                names.insert(name.to_owned());
            }
        }
    }
    for name in names {
        let Some(pid) = name
            .strip_prefix(WORKTREE_PREFIX)
            .and_then(|rest| rest.split('-').next())
            .and_then(|pid| pid.parse::<u32>().ok())
        else {
            continue;
        };
        if pid != std::process::id() && !process_running(pid) {
            discard_worktree(repo, &common.join(&name)).await;
        }
    }
}

/// Whether a process with this id runs; unknown counts as running, so nothing of it is touched.
#[cfg(unix)]
fn process_running(pid: u32) -> bool {
    let Some(pid) = i32::try_from(pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    else {
        return true;
    };
    !matches!(
        rustix::process::test_kill_process(pid),
        Err(rustix::io::Errno::SRCH)
    )
}

#[cfg(not(unix))]
fn process_running(_pid: u32) -> bool {
    true
}

/// A worktree name no other call or daemon uses: process id and a random number.
fn unique_worktree_name() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos()),
    );
    format!(
        "{WORKTREE_PREFIX}{}-{:016x}",
        std::process::id(),
        hasher.finish()
    )
}

/// `DeliveryDriver::commit_documents_to_session_branch` for the Git driver; the caller holds
/// the repository's lock and has checked `session_ref` is a plain app branch.
pub(crate) async fn commit_documents(
    repo: &Path,
    session_ref: &str,
    documents: &BTreeMap<String, Vec<u8>>,
    message: &str,
    env: &IdentityEnv,
    hook_env: Option<&[String]>,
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
    let common = common_dir(repo).await?;
    sweep_leftover_worktrees(repo, &common).await;
    let dest = common.join(unique_worktree_name());
    let mut guard = WorktreeGuard {
        repo: repo.to_path_buf(),
        dest: Some(dest.clone()),
    };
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
    let made = commit_in(repo, &dest, documents, message, env, hook_env).await;
    guard.dest = None;
    discard_worktree(repo, &dest).await;
    let Some(commit) = made? else {
        return Ok(None);
    };
    if let Some(reason) = busy(repo, session_ref, &worktree_branches(repo).await?).await? {
        return Err(ContractError::InvalidInput(format!(
            "{reason}; the documents were not committed"
        )));
    }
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
    env: &IdentityEnv,
    hook_env: Option<&[String]>,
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
    // Hooks run here; Git starts no background maintenance afterwards. The identity is the
    // one the driver reads (`env`), none from the daemon's environment.
    let out = git_with_hooks(
        dest,
        [
            "-c",
            "user.useConfigOnly=true",
            "-c",
            "maintenance.auto=false",
            "-c",
            "gc.auto=0",
            "commit",
            "-q",
            &message,
        ],
        &env.vars(),
        hook_env,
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
