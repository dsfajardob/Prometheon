#![forbid(unsafe_code)]

//! NESTED-03: a child session's branch made at a commit (`ensure_session_branch_at`) on
//! temporary local repositories. Children work on their own `prometheon/session-*` branches and
//! fold onto the branch above them in memory (`merge_card`), while the user's checkout and
//! `main` stay exactly as they were.

use std::{
    error::Error,
    path::{Path, PathBuf},
    process::Stdio,
};

use flow_contracts::{
    CommitAuthorMode, ContractError, DeliveryDriver, MergeCardRequest, MergeOutcome, SessionBranch,
    SessionId, session_branch_name,
};
use flow_git_cas::{GitDeliveryDriver, SharedRepoLocks};
use tempfile::TempDir;
use tokio::process::Command;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

async fn git(repo: &Path, args: &[&str]) -> TestResult<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .stdin(Stdio::null())
        .output()
        .await?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("git {args:?}: {stderr}").into());
    }
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

struct Repo {
    _tmp: TempDir,
    path: PathBuf,
    driver: GitDeliveryDriver,
}

impl Repo {
    /// `main` checked out with `a.txt` and `shared.txt`, and the user's unfinished work on top:
    /// an edit of `a.txt` in the working tree and a staged `staged.txt`.
    async fn new() -> TestResult<Self> {
        let tmp = TempDir::new()?;
        let path = tmp.path().join("repo");
        tokio::fs::create_dir_all(&path).await?;
        git(&path, &["init", "-q", "-b", "main"]).await?;
        git(&path, &["config", "user.name", "Repo Owner"]).await?;
        git(&path, &["config", "user.email", "owner@example.invalid"]).await?;
        git(&path, &["config", "commit.gpgsign", "false"]).await?;
        tokio::fs::write(path.join("a.txt"), "a\n").await?;
        tokio::fs::write(path.join("shared.txt"), "base\n").await?;
        git(&path, &["add", "a.txt", "shared.txt"]).await?;
        git(&path, &["commit", "-q", "--no-verify", "-m", "init"]).await?;
        tokio::fs::write(path.join("a.txt"), "user edit\n").await?;
        tokio::fs::write(path.join("staged.txt"), "staged\n").await?;
        git(&path, &["add", "staged.txt"]).await?;
        let driver = GitDeliveryDriver::new(SharedRepoLocks::default());
        Ok(Self {
            _tmp: tmp,
            path,
            driver,
        })
    }

    /// What the user has: `HEAD`, `main`, the index and the working tree.
    async fn user_state(&self) -> TestResult<Vec<String>> {
        let mut state = Vec::new();
        for args in [
            &["symbolic-ref", "HEAD"][..],
            &["rev-parse", "HEAD", "main"],
            &["ls-files", "--stage"],
            &["diff"],
        ] {
            state.push(git(&self.path, args).await?);
        }
        state.push(tokio::fs::read_to_string(self.path.join("a.txt")).await?);
        Ok(state)
    }

    async fn top(&self) -> TestResult<SessionBranch> {
        let sid = SessionId::new("ses_top");
        Ok(self
            .driver
            .ensure_session_branch(&self.path, &sid, "main", None)
            .await?)
    }

    async fn child(&self, id: &str, at: &str, known: Option<&str>) -> TestResult<SessionBranch> {
        let sid = SessionId::new(id);
        Ok(self
            .driver
            .ensure_session_branch_at(&self.path, &sid, at, known)
            .await?)
    }

    /// Commits `file` = `text` on `branch` from a checkout of its own, as a run does, and moves
    /// the branch there by compare-and-swap. Returns the new head.
    async fn work(&self, branch: &str, file: &str, text: &str) -> TestResult<String> {
        let tmp = TempDir::new()?;
        let wt = tmp.path().join("wt");
        let at = wt.to_str().ok_or("checkout path is not UTF-8")?;
        let old = git(&self.path, &["rev-parse", branch]).await?;
        git(&self.path, &["worktree", "add", "-q", "--detach", at, &old]).await?;
        tokio::fs::write(wt.join(file), text).await?;
        git(&wt, &["add", file]).await?;
        git(&wt, &["commit", "-q", "--no-verify", "-m", file]).await?;
        let head = git(&wt, &["rev-parse", "HEAD"]).await?;
        git(&self.path, &["worktree", "remove", "--force", at]).await?;
        let full = format!("refs/heads/{branch}");
        git(
            &self.path,
            &["update-ref", "--no-deref", &full, &head, &old],
        )
        .await?;
        Ok(head)
    }

    /// Folds `child`'s branch onto `onto` in memory, as the step that ran the child does.
    async fn fold(&self, onto: &str, child: &str) -> TestResult<MergeOutcome> {
        let req = MergeCardRequest {
            repo: self.path.clone(),
            session_branch: onto.to_owned(),
            card_branch: child.to_owned(),
            message: format!("Fold {child}"),
            author_mode: CommitAuthorMode::KeepAgentName,
            agent_name: None,
            expected_session_head: None,
            expected_card_head: None,
        };
        Ok(self.driver.merge_card(&req).await?)
    }
}

#[tokio::test]
async fn two_levels_of_children_fold_onto_the_parent_in_order_and_the_user_never_moves()
-> TestResult {
    let repo = Repo::new().await?;
    let before = repo.user_state().await?;
    let parent = repo.top().await?;
    let p1 = repo.work(&parent.name, "p.txt", "parent\n").await?;

    let child = repo.child("ses_child", &p1, None).await?;
    let name = session_branch_name(&SessionId::new("ses_child"));
    assert_eq!(
        (child.name.as_str(), child.head_commit.as_str()),
        (name.as_str(), p1.as_str())
    );
    // A child has no branch of the user to start from or deliver to.
    assert_eq!(child.base_branch, "");
    let c1 = repo.work(&child.name, "c.txt", "child\n").await?;
    let grand = repo.child("ses_grand", &c1, None).await?;
    assert_eq!(grand.head_commit, c1);
    repo.work(&grand.name, "g.txt", "grandchild\n").await?;

    for (onto, from) in [(&child.name, &grand.name), (&parent.name, &child.name)] {
        let folded = repo.fold(onto, from).await?;
        assert!(matches!(folded, MergeOutcome::Merged { .. }), "{folded:?}");
    }
    let range = format!("main..{}", parent.name);
    let log = ["log", "--topo-order", "--reverse", "--format=%s", &range];
    let order = git(&repo.path, &log).await?;
    let fold_grand = format!("Fold {}", grand.name);
    let fold_child = format!("Fold {}", child.name);
    let expected = ["p.txt", "c.txt", "g.txt", &fold_grand, &fold_child];
    assert_eq!(order.lines().collect::<Vec<_>>(), expected);
    let top_file = format!("{}:g.txt", parent.name);
    assert_eq!(git(&repo.path, &["show", &top_file]).await?, "grandchild");
    assert_eq!(repo.user_state().await?, before);
    Ok(())
}

#[tokio::test]
async fn conflicting_sibling_children_fail_naming_the_file_and_keep_the_earlier_fold() -> TestResult
{
    let repo = Repo::new().await?;
    let before = repo.user_state().await?;
    let parent = repo.top().await?;
    let first = repo.child("ses_first", &parent.head_commit, None).await?;
    let second = repo.child("ses_second", &parent.head_commit, None).await?;
    let first_work = repo.work(&first.name, "shared.txt", "first\n").await?;
    repo.work(&second.name, "shared.txt", "second\n").await?;

    let MergeOutcome::Merged { commit } = repo.fold(&parent.name, &first.name).await? else {
        return Err("the first child did not fold onto its parent".into());
    };
    let files = vec!["shared.txt".to_owned()];
    let refused = repo.fold(&parent.name, &second.name).await?;
    assert_eq!(refused, MergeOutcome::Conflict { files });
    assert_eq!(git(&repo.path, &["rev-parse", &parent.name]).await?, commit);
    let kept = ["merge-base", "--is-ancestor", &first_work, &parent.name];
    git(&repo.path, &kept).await?;
    let shared = format!("{}:shared.txt", parent.name);
    assert_eq!(git(&repo.path, &["show", &shared]).await?, "first");
    assert_eq!(repo.user_state().await?, before);
    Ok(())
}

#[tokio::test]
async fn a_restart_re_adopts_the_child_branch_at_its_start_commit_and_refuses_anything_else()
-> TestResult {
    let repo = Repo::new().await?;
    let base = git(&repo.path, &["rev-parse", "main"]).await?;
    let made = repo.child("ses_child", &base, None).await?;
    let name = made.name.clone();
    // A start that stopped before its binding was written, and one that wrote it.
    for known in [None, Some(name.as_str()), None] {
        assert_eq!(repo.child("ses_child", &base, known).await?, made);
    }
    let head = repo.work(&name, "c.txt", "child\n").await?;
    for known in [None, Some("prometheon/other")] {
        let taken = repo.child("ses_child", &base, known).await;
        assert!(
            matches!(&taken, Err(e) if e.to_string().contains("not this session's")),
            "{taken:?}"
        );
    }
    for _ in 0..2 {
        let again = repo.child("ses_child", &base, Some(&name)).await?;
        assert_eq!(
            (again.name.as_str(), again.head_commit.as_str()),
            (name.as_str(), head.as_str())
        );
    }

    let tree = git(&repo.path, &["rev-parse", "main^{tree}"]).await?;
    let (upper, peeled, zeros) = (
        base.to_uppercase(),
        format!("{base}^{{commit}}"),
        "0".repeat(40),
    );
    let (shape, missing) = ("full id of a commit", "not in this repository");
    let cases = [
        ("main", shape),
        ("HEAD", shape),
        ("refs/heads/main", shape),
        ("-n", shape),
        ("--all", shape),
        (&base[..12], shape),
        (upper.as_str(), shape),
        (peeled.as_str(), shape),
        (zeros.as_str(), missing),
        (tree.as_str(), missing),
    ];
    let bad = SessionId::new("ses_bad");
    for (at, says) in cases {
        let refused = (repo.driver)
            .ensure_session_branch_at(&repo.path, &bad, at, None)
            .await;
        assert!(
            matches!(&refused, Err(ContractError::InvalidInput(m)) if m.contains(says)),
            "{at}: {refused:?}"
        );
    }
    let branches = git(
        &repo.path,
        &["for-each-ref", "--format=%(refname)", "refs/heads"],
    )
    .await?;
    assert!(!branches.contains(&session_branch_name(&bad)));

    // A session branch that is a symbolic ref (here to `main`) is never written through.
    let sym = format!(
        "refs/heads/{}",
        session_branch_name(&SessionId::new("ses_sym"))
    );
    git(&repo.path, &["symbolic-ref", &sym, "refs/heads/main"]).await?;
    let through = repo.child("ses_sym", &base, None).await;
    assert!(
        matches!(&through, Err(e) if e.to_string().contains("symbolic ref")),
        "{through:?}"
    );
    assert_eq!(git(&repo.path, &["rev-parse", "main"]).await?, base);
    Ok(())
}
