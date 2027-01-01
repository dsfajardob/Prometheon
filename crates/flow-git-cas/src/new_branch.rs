//! Makes a branch of the person's that a session targets, when the session starts.
//!
//! Nothing here switches a checkout or reads user text as a Git option: every ref is passed in
//! full (`refs/heads/<name>`), the name passes [`branch_name_problem`] first, and the branch is
//! made with `git update-ref` at a commit resolved beforehand, with an empty old value so Git
//! refuses when the branch appeared meanwhile.

use std::path::{Path, PathBuf};

use flow_contracts::{
    BranchNameProblem, ContractResult, branch_name_key, branch_name_problem, clashing_branch,
    composed_branch_name, is_app_branch,
};

use crate::git_cmd::{git_raw, git_raw_env, is_full_hex};

/// A new branch checked against the repository, ready to be made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedBranch {
    /// The short name (`feature/login`), trimmed and composed ([`composed_branch_name`]).
    pub name: String,
    /// The local branch it starts from.
    pub start_from: String,
    /// The commit `start_from` pointed to when the branch was checked.
    pub start_commit: String,
    /// The repository's shared Git folder (one for all its checkouts and worktrees), so two
    /// folders of one repository make a branch once.
    pub repository: PathBuf,
    /// The branch exists already by exactly this name at the start commit: a start cut off after
    /// making it. Nothing is made, and nothing taken back.
    pub already_made: bool,
}

/// Why a new branch cannot be made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NewBranchRefusal {
    Name(BranchNameProblem),
    /// `start_from` is not a local branch with a commit (a repository with no commit yet has
    /// none).
    StartNotFound,
    /// A branch of that name exists already (in any letter case): the one found.
    Exists(String),
    /// An existing branch is a folder of the name, or the other way round: the one found.
    Clashes(String),
    /// A remote has a branch of that name that is not checked out here: the remote.
    OnRemote(String),
    /// The branch was made by someone else between the check and the start.
    AppearedMeanwhile,
    Git(String),
}

impl NewBranchRefusal {
    /// The field error code a refusal carries.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Name(problem) => problem.code(),
            Self::StartNotFound => "start_branch_not_found",
            Self::Exists(_) | Self::AppearedMeanwhile => "branch_exists",
            Self::Clashes(_) => "branch_name_clash",
            Self::OnRemote(_) => "branch_on_remote",
            Self::Git(_) => "branch_not_created",
        }
    }

    /// What went wrong and what to do, for the folder labelled `folder` and the names asked.
    #[must_use]
    pub fn message(&self, folder: &str, name: &str, start_from: &str) -> String {
        match self {
            Self::Name(problem) => problem.message(),
            Self::StartNotFound => format!(
                "'{start_from}' is not a branch of '{folder}' with a commit, so the new branch has \
                 nothing to start from. Choose another branch to start from."
            ),
            Self::Exists(existing) => format!(
                "'{folder}' already has a branch named '{existing}'. Choose it from the list, or \
                 type another name."
            ),
            Self::Clashes(existing) => format!(
                "'{name}' cannot sit beside the branch '{existing}' in '{folder}'. Type another \
                 name."
            ),
            Self::OnRemote(remote) => {
                format!("'{name}' exists on {remote}. Check it out first, or pick another name.")
            }
            Self::AppearedMeanwhile => format!(
                "A branch named '{name}' appeared in '{folder}' while the session was starting. \
                 Choose it from the list, or type another name."
            ),
            Self::Git(detail) => {
                format!("Git could not make the branch '{name}' in '{folder}': {detail}")
            }
        }
    }
}

impl std::fmt::Display for NewBranchRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Git(detail) => write!(f, "{}: {detail}", self.code()),
            Self::Name(_)
            | Self::StartNotFound
            | Self::Exists(_)
            | Self::Clashes(_)
            | Self::OnRemote(_)
            | Self::AppearedMeanwhile => f.write_str(self.code()),
        }
    }
}

impl std::error::Error for NewBranchRefusal {}

/// The full ref of a branch by its exact short name (a listed branch, or a new name already
/// composed): never rewritten, so a listed branch resolves as it is stored.
fn heads_ref(name: &str) -> String {
    format!("refs/heads/{name}")
}

/// The lines Git printed, or its failure.
async fn git_lines<const N: usize>(
    repo: &Path,
    args: [&str; N],
) -> Result<Vec<String>, NewBranchRefusal> {
    let out = git_raw(repo, args)
        .await
        .map_err(|err| NewBranchRefusal::Git(err.to_string()))?;
    if out.code != Some(0) {
        return Err(NewBranchRefusal::Git(out.stderr));
    }
    Ok(out.stdout.lines().map(|l| l.trim().to_owned()).collect())
}

/// Every local branch of `repo`, the app's own included, by short name.
async fn local_branches(repo: &Path) -> Result<Vec<String>, NewBranchRefusal> {
    let refs = git_lines(repo, ["for-each-ref", "--format=%(refname)", "refs/heads/"]).await?;
    Ok(refs
        .iter()
        .filter_map(|line| line.strip_prefix("refs/heads/"))
        .map(str::to_owned)
        .collect())
}

/// The remote that has a branch named `name` (in any letter case or Unicode form), if one does.
async fn remote_with(repo: &Path, name: &str) -> Result<Option<String>, NewBranchRefusal> {
    let mut remotes = git_lines(repo, ["remote"]).await?;
    // A remote whose name holds a `/` is matched before a shorter one it starts with.
    remotes.sort_by_key(|r| std::cmp::Reverse(r.len()));
    let refs = git_lines(
        repo,
        ["for-each-ref", "--format=%(refname)", "refs/remotes/"],
    )
    .await?;
    let key = branch_name_key(name);
    Ok(refs.iter().find_map(|line| {
        let rest = line.strip_prefix("refs/remotes/")?;
        let (remote, branch) = remotes
            .iter()
            .find_map(|r| {
                Some((
                    r.as_str(),
                    rest.strip_prefix(r.as_str())?.strip_prefix('/')?,
                ))
            })
            .or_else(|| rest.split_once('/'))?;
        (branch != "HEAD" && branch_name_key(branch) == key).then(|| remote.to_owned())
    }))
}

/// The repository's shared Git folder, one for every checkout and worktree of it.
async fn repository_of(repo: &Path) -> Result<PathBuf, NewBranchRefusal> {
    let args = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
    let common = git_lines(repo, args).await?;
    let common = PathBuf::from(common.first().map_or("", String::as_str));
    Ok(tokio::fs::canonicalize(&common).await.unwrap_or(common))
}

/// The commit a local branch points to, or `None` when it is not one.
async fn branch_commit(repo: &Path, branch: &str) -> ContractResult<Option<String>> {
    let spec = format!("{}^{{commit}}", heads_ref(branch));
    let out = git_raw(repo, ["rev-parse", "--verify", "--quiet", spec.as_str()]).await?;
    Ok((out.code == Some(0) && is_full_hex(&out.stdout)).then_some(out.stdout))
}

/// Checks that `name` can be made in `repo` from the local branch `start_from`, and finds the
/// commit it would start at. Writes nothing.
///
/// A branch of exactly that name already at the start commit is planned as
/// [`PlannedBranch::already_made`]: a start cut off after making it. The caller refuses it when a
/// session targets it already.
///
/// # Errors
/// The [`NewBranchRefusal`] that keeps it from being made.
pub async fn plan_new_branch(
    repo: &Path,
    name: &str,
    start_from: &str,
) -> Result<PlannedBranch, NewBranchRefusal> {
    // The new-name rules and the composed form are for the new name only.
    let name = composed_branch_name(name);
    if let Some(problem) = branch_name_problem(&name) {
        return Err(NewBranchRefusal::Name(problem));
    }
    let existing = local_branches(repo).await?;
    // The start is one of the folder's own branches by its exact listed name (never an app
    // branch), so nothing but a listed branch is ever resolved.
    let start_listed = existing
        .iter()
        .any(|b| b == start_from && !is_app_branch(b));
    if !start_listed {
        return Err(NewBranchRefusal::StartNotFound);
    }
    let start_commit = branch_commit(repo, start_from)
        .await
        .map_err(|err| NewBranchRefusal::Git(err.to_string()))?
        .ok_or(NewBranchRefusal::StartNotFound)?;
    let mut already_made = false;
    if let Some((found, same)) = clashing_branch(&name, &existing) {
        let at_start = found == name
            && found != start_from
            && branch_commit(repo, found)
                .await
                .map_err(|err| NewBranchRefusal::Git(err.to_string()))?
                .is_some_and(|commit| commit == start_commit);
        if !at_start {
            return Err(if same {
                NewBranchRefusal::Exists(found.to_owned())
            } else {
                NewBranchRefusal::Clashes(found.to_owned())
            });
        }
        already_made = true;
    } else if let Some(remote) = remote_with(repo, &name).await? {
        return Err(NewBranchRefusal::OnRemote(remote));
    }
    Ok(PlannedBranch {
        name,
        start_from: start_from.to_owned(),
        start_commit,
        repository: repository_of(repo).await?,
        already_made,
    })
}

/// Makes the planned branch at its start commit; no checkout changes. Refuses when the branch
/// exists by now.
///
/// # Errors
/// [`NewBranchRefusal::AppearedMeanwhile`] when it exists by now, else the Git failure.
pub async fn create_planned_branch(
    repo: &Path,
    plan: &PlannedBranch,
) -> Result<(), NewBranchRefusal> {
    if branch_name_problem(&plan.name).is_some() || !is_full_hex(&plan.start_commit) {
        return Err(NewBranchRefusal::Git(
            "the branch was not checked".to_owned(),
        ));
    }
    if plan.already_made {
        let now = branch_commit(repo, &plan.name)
            .await
            .map_err(|err| NewBranchRefusal::Git(err.to_string()))?;
        return if now.as_deref() == Some(plan.start_commit.as_str()) {
            Ok(())
        } else {
            Err(NewBranchRefusal::AppearedMeanwhile)
        };
    }
    let full = heads_ref(&plan.name);
    let reason = format!("branch: Created from {}", plan.start_from);
    let args = [
        "update-ref",
        "--no-deref",
        "-m",
        reason.as_str(),
        full.as_str(),
        plan.start_commit.as_str(),
        "",
    ];
    // Git's messages in English, so its "exists" is read whatever the person's language.
    let out = git_raw_env(repo, args, &[("LC_ALL", Some(std::ffi::OsStr::new("C")))])
        .await
        .map_err(|err| NewBranchRefusal::Git(err.to_string()))?;
    if out.code == Some(0) {
        return Ok(());
    }
    // Git's own "exists" (a ref file the disk folds together with this one) says the same.
    let now = local_branches(repo).await.unwrap_or_default();
    let git_says_exists =
        out.stderr.contains("already exists") || out.stderr.contains("exists; cannot create");
    if git_says_exists || clashing_branch(&plan.name, &now).is_some() {
        return Err(NewBranchRefusal::AppearedMeanwhile);
    }
    Err(NewBranchRefusal::Git(out.stderr))
}

/// Takes back a branch [`create_planned_branch`] made, only while it is still at its start
/// commit (a branch that moved since is left alone, and one that was
/// [`PlannedBranch::already_made`] is never taken).
///
/// # Errors
/// When Git cannot be run.
pub async fn remove_created_branch(repo: &Path, plan: &PlannedBranch) -> ContractResult<bool> {
    if plan.already_made
        || branch_name_problem(&plan.name).is_some()
        || !is_full_hex(&plan.start_commit)
    {
        return Ok(false);
    }
    let full = heads_ref(&plan.name);
    let args = [
        "update-ref",
        "--no-deref",
        "-d",
        full.as_str(),
        plan.start_commit.as_str(),
    ];
    Ok(git_raw(repo, args).await?.code == Some(0))
}

#[cfg(test)]
mod tests {
    use std::process::Stdio;

    use super::*;

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    fn git(dir: &Path, args: &[&str]) -> TestResult<String> {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=T",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(Stdio::null())
            .output()?;
        if !out.status.success() {
            return Err(format!("git {args:?}: {}", String::from_utf8_lossy(&out.stderr)).into());
        }
        Ok(String::from_utf8(out.stdout)?.trim().to_owned())
    }

    fn repo() -> TestResult<tempfile::TempDir> {
        let tmp = tempfile::TempDir::new()?;
        git(tmp.path(), &["init", "-b", "main"])?;
        std::fs::write(tmp.path().join("a.txt"), "a\n")?;
        git(tmp.path(), &["add", "-A"])?;
        git(tmp.path(), &["commit", "-m", "one"])?;
        git(tmp.path(), &["branch", "develop"])?;
        std::fs::write(tmp.path().join("a.txt"), "b\n")?;
        git(tmp.path(), &["commit", "-am", "two"])?;
        git(tmp.path(), &["branch", "prometheon/session-0000aaaa"])?;
        Ok(tmp)
    }

    #[tokio::test]
    async fn a_new_branch_starts_at_its_start_branch_and_the_checkout_stays() -> TestResult {
        let tmp = repo()?;
        let dir = tmp.path();
        let head_before = git(dir, &["symbolic-ref", "HEAD"])?;
        let status_before = git(dir, &["status", "--porcelain"])?;
        let plan = plan_new_branch(dir, " feature/login ", "develop").await?;
        assert_eq!(plan.name, "feature/login");
        assert_eq!(plan.start_commit, git(dir, &["rev-parse", "develop"])?);
        // Checking writes nothing.
        assert!(git(dir, &["branch", "--list", "feature/login"])?.is_empty());

        create_planned_branch(dir, &plan).await?;
        assert_eq!(
            git(dir, &["rev-parse", "refs/heads/feature/login"])?,
            plan.start_commit
        );
        assert_eq!(git(dir, &["symbolic-ref", "HEAD"])?, head_before);
        assert_eq!(git(dir, &["status", "--porcelain"])?, status_before);

        // Taken back only while it is still where it was made.
        assert!(remove_created_branch(dir, &plan).await?);
        assert!(git(dir, &["branch", "--list", "feature/login"])?.is_empty());
        create_planned_branch(dir, &plan).await?;
        git(dir, &["branch", "-f", "feature/login", "main"])?;
        assert!(!remove_created_branch(dir, &plan).await?);
        assert!(!git(dir, &["branch", "--list", "feature/login"])?.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn bad_option_looking_existing_and_clashing_names_are_refused() -> TestResult {
        let tmp = repo()?;
        let dir = tmp.path();
        let refs_before = git(dir, &["for-each-ref"])?;
        for (name, start, code) in [
            ("--force", "main", "invalid_branch_name"),
            ("-d", "main", "invalid_branch_name"),
            ("my branch", "main", "invalid_branch_name"),
            ("a..b", "main", "invalid_branch_name"),
            ("HEAD", "main", "invalid_branch_name"),
            ("prometheon/mine", "main", "app_branch_name"),
            ("Main", "main", "branch_exists"),
            ("develop", "main", "branch_exists"),
            ("main/next", "main", "branch_name_clash"),
            ("prometheon-ok", "--upload-pack=x", "start_branch_not_found"),
            ("prometheon-ok", "nope", "start_branch_not_found"),
            (
                "prometheon-ok",
                "prometheon/session-0000aaaa",
                "start_branch_not_found",
            ),
        ] {
            let refusal = plan_new_branch(dir, name, start).await.err();
            assert_eq!(refusal.map(|r| r.code()), Some(code), "{name} from {start}");
        }
        assert_eq!(git(dir, &["for-each-ref"])?, refs_before);
        Ok(())
    }

    #[tokio::test]
    async fn a_branch_that_appears_after_the_check_is_never_overwritten() -> TestResult {
        let tmp = repo()?;
        let dir = tmp.path();
        let plan = plan_new_branch(dir, "race", "develop").await?;
        git(dir, &["branch", "race", "main"])?;
        let theirs = git(dir, &["rev-parse", "race"])?;
        let refused = create_planned_branch(dir, &plan).await.err();
        assert_eq!(refused, Some(NewBranchRefusal::AppearedMeanwhile));
        assert_eq!(git(dir, &["rev-parse", "race"])?, theirs);
        Ok(())
    }

    #[tokio::test]
    async fn names_are_compared_as_a_case_blind_disk_and_a_remote_see_them() -> TestResult {
        let tmp = repo()?;
        let dir = tmp.path();
        git(dir, &["branch", "área", "main"])?;
        git(dir, &["tag", "v1", "main"])?;
        git(
            dir,
            &[
                "remote",
                "add",
                "origin",
                "https://example.invalid/shop.git",
            ],
        )?;
        let main = git(dir, &["rev-parse", "main"])?;
        git(
            dir,
            &["update-ref", "refs/remotes/origin/feature/remote", &main],
        )?;
        for (name, start, refusal) in [
            ("ÁREA", "main", NewBranchRefusal::Exists("área".to_owned())),
            (
                "A\u{301}REA",
                "main",
                NewBranchRefusal::Exists("área".to_owned()),
            ),
            (
                "feature/remote",
                "main",
                NewBranchRefusal::OnRemote("origin".to_owned()),
            ),
            (
                "Feature/Remote",
                "main",
                NewBranchRefusal::OnRemote("origin".to_owned()),
            ),
            ("from-a-tag", "v1", NewBranchRefusal::StartNotFound),
            ("main", "main", NewBranchRefusal::Exists("main".to_owned())),
        ] {
            let refused = plan_new_branch(dir, name, start).await.err();
            assert_eq!(refused, Some(refusal), "{name} from {start}");
        }
        // Typed decomposed, the branch is made composed.
        let plan = plan_new_branch(dir, "cafe\u{301}", "main").await?;
        assert_eq!(plan.name, "café");
        Ok(())
    }

    #[tokio::test]
    async fn names_fold_as_the_disk_does_and_a_start_is_taken_as_listed() -> TestResult {
        let tmp = repo()?;
        let dir = tmp.path();
        git(dir, &["branch", "fix/straße", "main"])?;
        git(dir, &["branch", "οδοσ", "main"])?;
        for (name, found) in [("fix/strasse", "fix/straße"), ("ΟΔΟΣ", "οδοσ")] {
            let refused = plan_new_branch(dir, name, "main").await.err();
            assert_eq!(
                refused,
                Some(NewBranchRefusal::Exists(found.to_owned())),
                "{name}"
            );
        }
        // A listed branch the new-name rules would refuse is still a start, by its exact name.
        git(dir, &["branch", "old\u{200B}name", "develop"])?;
        let plan = plan_new_branch(dir, "from-old", "old\u{200B}name").await?;
        assert_eq!(plan.start_commit, git(dir, &["rev-parse", "develop"])?);
        let trimmed = plan_new_branch(dir, "from-old", " develop ").await.err();
        assert_eq!(trimmed, Some(NewBranchRefusal::StartNotFound));
        Ok(())
    }

    #[tokio::test]
    async fn a_start_cut_off_after_making_the_branch_finds_it_made() -> TestResult {
        let tmp = repo()?;
        let dir = tmp.path();
        let first = plan_new_branch(dir, "cut", "develop").await?;
        assert!(!first.already_made);
        create_planned_branch(dir, &first).await?;
        let again = plan_new_branch(dir, "cut", "develop").await?;
        assert!(again.already_made);
        assert_eq!(again.start_commit, first.start_commit);
        create_planned_branch(dir, &again).await?;
        // A branch found made is never taken back.
        assert!(!remove_created_branch(dir, &again).await?);
        assert!(!git(dir, &["branch", "--list", "cut"])?.is_empty());
        // From another start it is a branch that exists.
        let other = plan_new_branch(dir, "cut", "main").await.err();
        assert_eq!(other, Some(NewBranchRefusal::Exists("cut".to_owned())));

        // A worktree of the repository is the same repository.
        let wt = tempfile::TempDir::new()?;
        let wt_dir = wt.path().join("wt");
        let wt_arg = wt_dir.to_string_lossy().into_owned();
        git(dir, &["worktree", "add", "--detach", &wt_arg, "main"])?;
        let there = plan_new_branch(&wt_dir, "elsewhere", "main").await?;
        assert_eq!(there.repository, first.repository);
        Ok(())
    }

    #[tokio::test]
    async fn a_repository_without_a_commit_has_nothing_to_start_from() -> TestResult {
        let tmp = tempfile::TempDir::new()?;
        git(tmp.path(), &["init", "-b", "main"])?;
        let refused = plan_new_branch(tmp.path(), "feature", "main").await.err();
        assert_eq!(refused, Some(NewBranchRefusal::StartNotFound));
        Ok(())
    }
}
