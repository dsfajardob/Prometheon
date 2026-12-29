//! Scoped Git bundles for a session export (EPC-012 FTR-EXPORT).
//!
//! A bundle holds only the session's own refs (`prometheon/…` branches and `refs/flows/…` hidden
//! refs), never another ref of the repository (a user branch, a tag, a stash, `HEAD`), and none
//! of the commits that a user branch, a remote-tracking ref or a tag reaches. Only a repository
//! the session created and that has no such ref gives the session refs' whole history. When the
//! cut cannot be guaranteed the bundle is omitted with a reason, never widened.

use std::path::Path;

use flow_contracts::{APP_BRANCH_PREFIX, ContractResult};

use crate::git_cmd::{run_git_checked, run_git_probe};

/// The hidden refs a run keeps its loop snapshots under.
const HIDDEN_REF_PREFIX: &str = "refs/flows/";

/// What to bundle and where to write it.
#[derive(Clone, Copy, Debug)]
pub struct ExportBundleRequest<'a> {
    /// The repository (a working tree or its `.git`).
    pub repo: &'a Path,
    /// The session's refs: `prometheon/…` branch names, `refs/heads/prometheon/…` or
    /// `refs/flows/…`. Anything else is refused.
    pub session_refs: &'a [String],
    /// The session created this repository: when no user branch, remote-tracking ref or tag
    /// marks where the user's history ends, the session refs' whole history is the session's.
    /// Only the session's refs are bundled either way.
    pub session_created_repo: bool,
    /// The bundle file to write; nothing is written when the outcome is `Omitted`.
    pub out_file: &'a Path,
}

/// Why a repository's bundle was left out of the export.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BundleOmitReason {
    /// The folder is not a Git repository.
    NotAGitRepository,
    /// The session has no ref in this repository.
    NoSessionRefs,
    /// A session ref is not session-scoped (a user branch or tag was asked for).
    RefNotSessionScoped,
    /// The repository is the user's and no branch of theirs marks where its history ends, so
    /// the session's commits cannot be cut from it.
    UserRepositoryHistory,
    /// The session's refs hold no commit that the user's branches do not already hold.
    NoSessionCommits,
}

impl BundleOmitReason {
    /// The sentence the export manifest carries.
    #[must_use]
    pub fn message(self) -> &'static str {
        match self {
            Self::NotAGitRepository => "The folder is not a Git repository.",
            Self::NoSessionRefs => "The session made no branch in this repository.",
            Self::RefNotSessionScoped => {
                "Only the session's own branches are exported; a user branch was refused."
            }
            Self::UserRepositoryHistory => {
                "The repository belongs to the user; its history is never exported."
            }
            Self::NoSessionCommits => "The session's branches hold no commit of their own.",
        }
    }
}

/// What [`create_export_bundle`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExportBundleOutcome {
    /// The bundle was written with these refs. `user_history_excluded` is true when the
    /// commits of the user's branches were cut out.
    Bundled {
        refs: Vec<String>,
        user_history_excluded: bool,
    },
    Omitted(BundleOmitReason),
}

/// Whether `reference` is one of the session's own: a `prometheon/…` branch or a hidden ref.
#[must_use]
pub fn is_session_scoped_ref(reference: &str) -> bool {
    let branch = reference.strip_prefix("refs/heads/").unwrap_or(reference);
    let safe = !reference.is_empty()
        && !reference.starts_with('-')
        && !reference.contains("..")
        && !reference
            .chars()
            .any(|c| c.is_whitespace() || c.is_control());
    safe && (branch.starts_with(APP_BRANCH_PREFIX) || reference.starts_with(HIDDEN_REF_PREFIX))
}

/// Whether every root commit of `repo` was made at or after `session_created_at_ms`: the
/// session created the repository. False when it cannot be read.
pub async fn is_session_created_repo(repo: &Path, session_created_at_ms: i64) -> bool {
    let Some(roots) = run_git_probe(repo, &["rev-list", "--max-parents=0", "--all"]).await else {
        return false;
    };
    let roots: Vec<&str> = roots.lines().filter(|l| !l.trim().is_empty()).collect();
    if roots.is_empty() {
        return false;
    }
    let since_secs = session_created_at_ms.div_euclid(1000);
    for root in roots {
        let when = run_git_probe(repo, &["show", "-s", "--format=%ct", root]).await;
        match when.and_then(|t| t.trim().parse::<i64>().ok()) {
            Some(secs) if secs >= since_secs => {}
            Some(_) | None => return false,
        }
    }
    true
}

/// Writes the session's bundle of `req.repo` to `req.out_file`, or says why it is omitted.
///
/// # Errors
/// Fails when Git cannot write a bundle it was able to plan (disk full, unreadable objects).
pub async fn create_export_bundle(
    req: ExportBundleRequest<'_>,
) -> ContractResult<ExportBundleOutcome> {
    if run_git_probe(req.repo, &["rev-parse", "--git-dir"])
        .await
        .is_none()
    {
        return Ok(ExportBundleOutcome::Omitted(
            BundleOmitReason::NotAGitRepository,
        ));
    }
    if req.session_refs.iter().any(|r| !is_session_scoped_ref(r)) {
        return Ok(ExportBundleOutcome::Omitted(
            BundleOmitReason::RefNotSessionScoped,
        ));
    }
    let out = req.out_file.to_string_lossy().into_owned();
    let mut refs = Vec::new();
    for reference in req.session_refs {
        let full = full_ref(reference);
        let commit = format!("{full}^{{commit}}");
        if run_git_probe(req.repo, &["rev-parse", "--verify", "--quiet", &commit])
            .await
            .is_some()
            && !refs.contains(&full)
        {
            refs.push(full);
        }
    }
    if refs.is_empty() {
        return Ok(ExportBundleOutcome::Omitted(
            BundleOmitReason::NoSessionRefs,
        ));
    }
    let user_branches = user_branches(req.repo).await;
    let cut = !user_branches.is_empty() || has_remote_or_tag(req.repo).await;
    if !cut && !req.session_created_repo {
        return Ok(ExportBundleOutcome::Omitted(
            BundleOmitReason::UserRepositoryHistory,
        ));
    }
    let mut args = refs.clone();
    if cut {
        // Whatever the user's branches, remote-tracking refs or tags reach is theirs, also a
        // commit the base branch no longer holds after an amend, a rebase or a delete.
        args.push("--not".to_owned());
        args.extend(user_branches);
        args.extend(["--remotes".to_owned(), "--tags".to_owned()]);
    }
    Ok(if bundle(req.repo, &out, &args).await? {
        ExportBundleOutcome::Bundled {
            refs,
            user_history_excluded: cut,
        }
    } else {
        ExportBundleOutcome::Omitted(BundleOmitReason::NoSessionCommits)
    })
}

/// Whether `repo` has a remote-tracking ref or a tag; true when that cannot be read, so the
/// cut is kept.
async fn has_remote_or_tag(repo: &Path) -> bool {
    let args = [
        "for-each-ref",
        "--count=1",
        "--format=%(refname)",
        "refs/remotes/",
        "refs/tags/",
    ];
    run_git_probe(repo, &args)
        .await
        .is_none_or(|listed| !listed.trim().is_empty())
}

fn full_ref(reference: &str) -> String {
    if reference.starts_with("refs/") {
        reference.to_owned()
    } else {
        format!("refs/heads/{reference}")
    }
}

/// The local branches that are not the app's, as full ref names.
async fn user_branches(repo: &Path) -> Vec<String> {
    let listed = run_git_probe(
        repo,
        &["for-each-ref", "--format=%(refname)", "refs/heads/"],
    )
    .await
    .unwrap_or_default();
    listed
        .lines()
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .filter(|r| {
            !r.trim_start_matches("refs/heads/")
                .starts_with(APP_BRANCH_PREFIX)
        })
        .map(str::to_owned)
        .collect()
}

/// Runs `git bundle create`: false when the selection is empty (nothing written), not an error.
async fn bundle(repo: &Path, out: &str, revs: &[String]) -> ContractResult<bool> {
    let mut args = Vec::with_capacity(3 + revs.len());
    args.extend(["bundle", "create", out]);
    args.extend(revs.iter().map(String::as_str));
    match run_git_checked(repo, &args).await {
        Ok(_) => Ok(true),
        Err(err) if err.to_string().contains("empty bundle") => Ok(false),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_app_branches_and_hidden_refs_are_session_scoped() {
        for ok in [
            "prometheon/session-1a2b3c4d",
            "refs/heads/prometheon/run-0a1b2c3d/dev",
            "refs/flows/run_1/node/iter_2",
        ] {
            assert!(is_session_scoped_ref(ok), "{ok}");
        }
        for refused in [
            "main",
            "refs/heads/main",
            "refs/tags/v1",
            "-prometheon/x",
            "prometheon/../main",
            "prometheon/a b",
            "",
        ] {
            assert!(!is_session_scoped_ref(refused), "{refused}");
        }
    }
}
