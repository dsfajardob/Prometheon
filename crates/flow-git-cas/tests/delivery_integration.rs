#![forbid(unsafe_code)]

//! DELIVERY-03: `DeliveryDriver::deliver` on temporary local repositories. Every test runs in a
//! child process with an isolated HOME and no system Git config.

use std::{error::Error, path::Path};

use flow_contracts::{
    CommitAuthorMode, DeliverRequest, DeliveryDriver, DeliveryId, DeliveryOutcome, SessionId,
};
use flow_git_cas::{GitDeliveryDriver, SharedRepoLocks};
use tempfile::TempDir;
use tokio::process::Command;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

const CHILD: &str = "PROMETHEON_TEST_DELIVERY_CHILD";

/// Runs test `name` again in a child process with an isolated HOME; `true` inside that child.
async fn in_isolated_home(name: &str) -> TestResult<bool> {
    if std::env::var_os(CHILD).is_some() {
        return Ok(true);
    }
    let home = TempDir::new()?;
    let mut child = Command::new(std::env::current_exe()?);
    child
        .args(["--exact", name])
        .env(CHILD, "1")
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::null());
    for key in [
        "GIT_CONFIG_GLOBAL",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
    ] {
        child.env_remove(key);
    }
    let out = child.output().await?;
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && text.contains("1 passed"), "{text}");
    Ok(false)
}

async fn git(repo: &Path, args: &[&str]) -> TestResult<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .await?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "git {args:?}: {stderr}");
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

async fn commit(repo: &Path, files: &[(&str, &str)], message: &str) -> TestResult<String> {
    for (path, text) in files {
        tokio::fs::write(repo.join(path), text).await?;
        git(repo, &["add", "-f", "--", path]).await?;
    }
    git(repo, &["commit", "-q", "--no-verify", "-m", message]).await?;
    git(repo, &["rev-parse", "HEAD"]).await
}

/// A repository on `main` (checked out), a `release` branch, and a session branch with work:
/// `a.txt` changed, `b.txt` and the ignored `build.log` added.
struct Fixture {
    _tmp: TempDir,
    repo: std::path::PathBuf,
    driver: GitDeliveryDriver,
    session: String,
}

impl Fixture {
    async fn new() -> TestResult<Self> {
        let tmp = TempDir::new()?;
        let repo = tmp.path().join("repo");
        tokio::fs::create_dir_all(&repo).await?;
        git(&repo, &["init", "-q", "-b", "main"]).await?;
        git(&repo, &["config", "user.name", "Repo Owner"]).await?;
        git(&repo, &["config", "user.email", "owner@example.invalid"]).await?;
        git(&repo, &["config", "commit.gpgsign", "false"]).await?;
        commit(
            &repo,
            &[("a.txt", "1\n2\n3\n"), (".gitignore", "*.log\n")],
            "init",
        )
        .await?;
        git(&repo, &["branch", "release"]).await?;
        let driver = GitDeliveryDriver::new(SharedRepoLocks::default());
        let sid = SessionId::new("ses_delivery");
        let session = driver
            .ensure_session_branch(&repo, &sid, "main", None)
            .await?
            .name;
        git(&repo, &["switch", "-q", &session]).await?;
        let files = [
            ("a.txt", "one\n2\n3\n"),
            ("b.txt", "b\n"),
            ("build.log", "log\n"),
        ];
        commit(&repo, &files, "session work").await?;
        git(&repo, &["switch", "-q", "main"]).await?;
        Ok(Self {
            _tmp: tmp,
            repo,
            driver,
            session,
        })
    }

    async fn deliver(&self, target: &str) -> TestResult<DeliveryOutcome> {
        let req = DeliverRequest {
            delivery_id: DeliveryId::new("dlv_1"),
            repo: self.repo.clone(),
            session_branch: self.session.clone(),
            target_branch: target.to_owned(),
            message: "Deliver session".to_owned(),
            author_mode: CommitAuthorMode::KeepAgentName,
        };
        Ok(self.driver.deliver(&req).await?)
    }

    /// Runs `args` with the session branch open, then commits.
    async fn on_session(&self, args: &[&str]) -> TestResult {
        git(&self.repo, &["switch", "-q", &self.session]).await?;
        git(&self.repo, args).await?;
        git(&self.repo, &["commit", "-q", "--no-verify", "-m", "more"]).await?;
        git(&self.repo, &["switch", "-q", "main"]).await?;
        Ok(())
    }

    async fn head(&self, branch: &str) -> TestResult<String> {
        git(&self.repo, &["rev-parse", branch]).await
    }
}

#[tokio::test]
async fn open_checkout_fast_forwards_to_the_session_work() -> TestResult {
    if !in_isolated_home("open_checkout_fast_forwards_to_the_session_work").await? {
        return Ok(());
    }
    let fx = Fixture::new().await?;
    let (old, session) = (fx.head("main").await?, fx.head(&fx.session).await?);
    let outcome = fx.deliver("main").await?;
    let expected = DeliveryOutcome::Delivered {
        previous_head: old,
        delivered_head: session,
    };
    assert_eq!(outcome, expected);
    assert_eq!(
        tokio::fs::read_to_string(fx.repo.join("b.txt")).await?,
        "b\n"
    );
    assert_eq!(git(&fx.repo, &["status", "--porcelain"]).await?, "");
    Ok(())
}

#[tokio::test]
async fn branch_not_open_moves_by_update_ref_with_a_merge_commit() -> TestResult {
    if !in_isolated_home("branch_not_open_moves_by_update_ref_with_a_merge_commit").await? {
        return Ok(());
    }
    let fx = Fixture::new().await?;
    git(&fx.repo, &["switch", "-q", "release"]).await?;
    let old = commit(&fx.repo, &[("c.txt", "c\n")], "release fix").await?;
    git(&fx.repo, &["switch", "-q", "main"]).await?;
    let main = fx.head("main").await?;
    let DeliveryOutcome::Delivered {
        previous_head,
        delivered_head,
    } = fx.deliver("release").await?
    else {
        return Err("not delivered".into());
    };
    assert_eq!(previous_head, old);
    assert_eq!(fx.head("release").await?, delivered_head);
    let shown = git(
        &fx.repo,
        &["show", "-s", "--format=%P|%cn|%B", &delivered_head],
    )
    .await?;
    let session = fx.head(&fx.session).await?;
    assert_eq!(shown, format!("{old} {session}|Repo Owner|Deliver session"));
    // The open checkout (main) is untouched.
    assert_eq!(fx.head("HEAD").await?, main);
    assert!(!fx.repo.join("b.txt").exists());
    Ok(())
}

#[tokio::test]
async fn changes_in_the_way_refuse_with_their_files_and_change_nothing() -> TestResult {
    if !in_isolated_home("changes_in_the_way_refuse_with_their_files_and_change_nothing").await? {
        return Ok(());
    }
    let fx = Fixture::new().await?;
    let old = fx.head("main").await?;
    // Unstaged edit to a changed file, a staged and an ignored file at added paths, and an
    // untracked file the update does not touch.
    let dirty = [
        ("a.txt", "mine\n"),
        ("b.txt", "staged\n"),
        ("build.log", "x\n"),
        ("n.txt", "n\n"),
    ];
    for (path, text) in dirty {
        tokio::fs::write(fx.repo.join(path), text).await?;
    }
    git(&fx.repo, &["add", "--", "b.txt"]).await?;
    let DeliveryOutcome::Refused { reason, files } = fx.deliver("main").await? else {
        return Err("not refused".into());
    };
    assert!(reason.contains("uncommitted changes"), "{reason}");
    assert_eq!(
        files,
        Some(vec!["a.txt".into(), "b.txt".into(), "build.log".into()])
    );
    assert_eq!(fx.head("main").await?, old);
    assert_eq!(
        tokio::fs::read_to_string(fx.repo.join("a.txt")).await?,
        "mine\n"
    );
    Ok(())
}

#[tokio::test]
async fn a_conflict_names_its_files_and_changes_nothing() -> TestResult {
    if !in_isolated_home("a_conflict_names_its_files_and_changes_nothing").await? {
        return Ok(());
    }
    let fx = Fixture::new().await?;
    let old = commit(&fx.repo, &[("a.txt", "uno\n2\n3\n")], "main edit").await?;
    let outcome = fx.deliver("main").await?;
    assert_eq!(
        outcome,
        DeliveryOutcome::Conflict {
            files: vec!["a.txt".into()]
        }
    );
    assert_eq!(fx.head("main").await?, old);
    assert_eq!(git(&fx.repo, &["status", "--porcelain"]).await?, "");
    Ok(())
}

#[tokio::test]
async fn a_case_only_rename_is_not_in_the_way() -> TestResult {
    if !in_isolated_home("a_case_only_rename_is_not_in_the_way").await? {
        return Ok(());
    }
    let fx = Fixture::new().await?;
    fx.on_session(&["mv", "a.txt", "A.txt"]).await?;
    let outcome = fx.deliver("main").await?;
    assert!(
        matches!(outcome, DeliveryOutcome::Delivered { .. }),
        "{outcome:?}"
    );
    assert!(git(&fx.repo, &["ls-files"]).await?.contains("A.txt"));
    Ok(())
}

#[tokio::test]
async fn an_ignored_file_blocking_an_added_folder_is_kept() -> TestResult {
    if !in_isolated_home("an_ignored_file_blocking_an_added_folder_is_kept").await? {
        return Ok(());
    }
    let fx = Fixture::new().await?;
    tokio::fs::create_dir_all(fx.repo.join("out.log")).await?;
    tokio::fs::write(fx.repo.join("out.log/f.txt"), "f\n").await?;
    fx.on_session(&["add", "-f", "--", "out.log/f.txt"]).await?;
    // An ignored file where the update needs a folder.
    tokio::fs::write(fx.repo.join("out.log"), "mine\n").await?;
    let old = fx.head("main").await?;
    let outcome = fx.deliver("main").await?;
    assert!(
        matches!(outcome, DeliveryOutcome::Refused { files: None, .. }),
        "{outcome:?}"
    );
    assert_eq!(fx.head("main").await?, old);
    assert_eq!(
        tokio::fs::read_to_string(fx.repo.join("out.log")).await?,
        "mine\n"
    );
    Ok(())
}

#[tokio::test]
async fn a_bisect_or_an_unreachable_locked_worktree_refuses() -> TestResult {
    if !in_isolated_home("a_bisect_or_an_unreachable_locked_worktree_refuses").await? {
        return Ok(());
    }
    // (target, setup, refused)
    let cases: [(&str, &[&[&str]], bool); 3] = [
        ("main", &[&["bisect", "start", "main"]], true),
        (
            "release",
            &[
                &["worktree", "add", "-q", "../wt", "release"],
                &["worktree", "lock", "../wt"],
            ],
            true,
        ),
        (
            "release",
            &[&["worktree", "add", "-q", "../wt", "release"]],
            false,
        ),
    ];
    for (target, setup, refused) in cases {
        let fx = Fixture::new().await?;
        for args in setup {
            git(&fx.repo, args).await?;
        }
        if target == "release" {
            tokio::fs::remove_dir_all(fx.repo.join("../wt")).await?;
        }
        let old = fx.head(target).await?;
        let outcome = fx.deliver(target).await?;
        let was_refused = matches!(outcome, DeliveryOutcome::Refused { files: None, .. });
        assert_eq!(was_refused, refused, "{target} {setup:?}: {outcome:?}");
        assert_eq!(fx.head(target).await? == old, refused);
    }
    Ok(())
}
