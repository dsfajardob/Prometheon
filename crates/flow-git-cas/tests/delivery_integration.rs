#![forbid(unsafe_code)]

//! DELIVERY-03, DELIVERY-04 and DOCUMENTS-03: `DeliveryDriver::deliver`, `bring_target_in`,
//! `list_local_branches`, `tidy_branches`, `ensure_session_branch`, documents of record
//! (probe, commit onto the session branch, changed by a card merge) on temporary local
//! repositories. Every test runs in a
//! child process with an isolated HOME and no system Git config.

use std::{error::Error, path::Path};

use flow_contracts::{
    BringInOutcome, BringSessionInRequest, CommitAuthorMode, ContractError, DeliverRequest,
    DeliveryDriver, DeliveryId, DeliveryOutcome, MergeCardRequest, MergeOutcome,
    ProjectDocumentsSettings, SessionBranch, SessionId, card_branch_name,
};
use flow_git_cas::{
    GitDeliveryDriver, SharedRepoLocks, extract_changed_documents, probe_documents,
};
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
        .env("GIT_CONFIG_GLOBAL", home.path().join("gitconfig"))
        .stdin(std::process::Stdio::null());
    // No identity or date from the environment: commits are the repository's identity.
    let keys = [
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
        "GIT_AUTHOR_NAME",
        "GIT_AUTHOR_EMAIL",
        "GIT_AUTHOR_DATE",
        "GIT_COMMITTER_NAME",
        "GIT_COMMITTER_EMAIL",
        "GIT_COMMITTER_DATE",
        "EMAIL",
    ];
    for key in keys {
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
        self.deliver_as(target, CommitAuthorMode::KeepAgentName)
            .await
    }

    async fn deliver_as(
        &self,
        target: &str,
        author_mode: CommitAuthorMode,
    ) -> TestResult<DeliveryOutcome> {
        let req = DeliverRequest {
            delivery_id: DeliveryId::new("dlv_1"),
            repo: self.repo.clone(),
            session_branch: self.session.clone(),
            target_branch: target.to_owned(),
            message: "Deliver session".to_owned(),
            author_mode,
            session_id: Some(SessionId::new("ses_delivery")),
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

    fn session_branch(&self) -> SessionBranch {
        SessionBranch {
            name: self.session.clone(),
            head_commit: String::new(),
            base_branch: "main".to_owned(),
        }
    }

    /// The card branch `code` of the fixture's session, made at `at`.
    async fn card(&self, code: &str, at: &str) -> TestResult<String> {
        let name = card_branch_name(&SessionId::new("ses_delivery"), code).ok_or("no name")?;
        git(&self.repo, &["branch", &name, at]).await?;
        Ok(name)
    }
}

#[tokio::test]
async fn open_checkout_fast_forwards_to_the_session_work() -> TestResult {
    if !in_isolated_home("open_checkout_fast_forwards_to_the_session_work").await? {
        return Ok(());
    }
    let fx = Fixture::new().await?;
    let (old, session) = (fx.head("main").await?, fx.head(&fx.session).await?);
    let DeliveryOutcome::Delivered {
        previous_head,
        delivered_head,
    } = fx.deliver("main").await?
    else {
        return Err("not delivered".into());
    };
    assert_eq!(previous_head, old);
    // One squash commit on the target: the session's tree, the target its only parent.
    assert_eq!(fx.head("main").await?, delivered_head);
    assert_eq!(git(&fx.repo, &["rev-parse", "main^"]).await?, old);
    assert_eq!(
        fx.head("main^{tree}").await?,
        fx.head(&format!("{session}^{{tree}}")).await?
    );
    assert_eq!(
        tokio::fs::read_to_string(fx.repo.join("b.txt")).await?,
        "b\n"
    );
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
    let trailers = format!("Prometheon-Session: ses_delivery\nPrometheon-Session-Head: {session}");
    assert_eq!(
        shown,
        format!("{old}|Repo Owner|Deliver session\n\n{trailers}")
    );
    // The open checkout (main) is untouched.
    assert_eq!(fx.head("HEAD").await?, main);
    assert!(!fx.repo.join("b.txt").exists());
    Ok(())
}

/// Decision 3, squash on delivery: the target gets one commit with the session's tree and
/// none of the session's commits (an engine checkpoint among them); a later delivery merges
/// from the tip the squash recorded, so lines changed again come in without a conflict, the
/// user's own commit stays, and the branches count as delivered.
#[tokio::test]
async fn a_delivery_is_one_squash_and_checkpoints_never_reach_the_target() -> TestResult {
    if !in_isolated_home("a_delivery_is_one_squash_and_checkpoints_never_reach_the_target").await? {
        return Ok(());
    }
    let fx = Fixture::new().await?;
    let card = fx.card("C-1", &fx.session).await?;
    let checkpoint = "Checkpoint: the work coder left uncommitted\n\n\
                      Prometheon-Checkpoint: refs/prometheon/checkpoints/x/iter_1";
    fx.commit_on(&fx.session, &[("c.txt", "c\n")], checkpoint)
        .await?;
    let checkpoint_commit = fx.head(&fx.session).await?;
    let old = fx.head("main").await?;
    let DeliveryOutcome::Delivered {
        previous_head,
        delivered_head,
    } = fx.deliver("main").await?
    else {
        return Err("not delivered".into());
    };
    assert_eq!(previous_head, old);
    let range = format!("{old}..main");
    assert_eq!(git(&fx.repo, &["rev-list", "--count", &range]).await?, "1");
    let reached = ["merge-base", "--is-ancestor", &checkpoint_commit, "main"];
    let out = Command::new("git")
        .arg("-C")
        .arg(&fx.repo)
        .args(reached)
        .output()
        .await?;
    assert_eq!(out.status.code(), Some(1), "the checkpoint is not on main");
    let messages = git(&fx.repo, &["log", "--format=%B", "main"]).await?;
    assert!(!messages.contains("Checkpoint:"), "{messages}");
    assert!(!messages.contains("refs/prometheon"), "{messages}");
    assert!(messages.starts_with("Deliver session\n"), "{messages}");
    let tree = |rev: &str| format!("{rev}^{{tree}}");
    assert_eq!(
        fx.head(&tree("main")).await?,
        fx.head(&tree(&fx.session)).await?
    );
    let undelivered = fx
        .driver
        .undelivered_branches(&fx.repo, "main", "prometheon/")
        .await?;
    assert!(undelivered.is_empty(), "{undelivered:?}");
    let brought = (card.as_str(), "C-1");
    assert!(
        fx.driver
            .brought_card(&fx.repo, brought, &old, &delivered_head)
            .await?
    );

    // More work on the same lines, the user's own commit on the target: one more squash.
    fx.commit_on(&fx.session, &[("a.txt", "ONE\n2\n3\n")], "card two")
        .await?;
    let user = commit(&fx.repo, &[("u.txt", "user\n")], "user work").await?;
    let DeliveryOutcome::Delivered {
        previous_head,
        delivered_head: again,
    } = fx.deliver("main").await?
    else {
        return Err("not delivered again".into());
    };
    assert_eq!(previous_head, user);
    assert_eq!(git(&fx.repo, &["rev-parse", "main^"]).await?, user);
    for (path, text) in [("a.txt", "ONE\n2\n3"), ("c.txt", "c"), ("u.txt", "user")] {
        assert_eq!(
            git(&fx.repo, &["show", &format!("main:{path}")]).await?,
            text
        );
    }
    assert!(
        !fx.driver
            .brought_card(&fx.repo, brought, &user, &again)
            .await?
    );
    // Nothing new: nothing changes.
    let outcome = fx.deliver("main").await?;
    let same = DeliveryOutcome::Delivered {
        previous_head: again.clone(),
        delivered_head: again,
    };
    assert_eq!(outcome, same);
    Ok(())
}

/// A message worded from a card's text can neither hide nor forge the delivery's trailers: a
/// brief holding Git's scissors line (with `#`, with each comment string the repository sets,
/// and with another prefix) under a forged `Prometheon-Session-Head`, a NUL and a very long line
/// still lands, and the commit's trailers read back the real session tip; the message reaches
/// Git on stdin and ends with a newline.
#[tokio::test]
async fn a_message_cannot_hide_or_forge_the_delivery_trailers() -> TestResult {
    if !in_isolated_home("a_message_cannot_hide_or_forge_the_delivery_trailers").await? {
        return Ok(());
    }
    let fx = Fixture::new().await?;
    // Both set: Git takes the one set last, so both count.
    git(&fx.repo, &["config", "core.commentString", "&"]).await?;
    git(&fx.repo, &["config", "core.commentChar", "%"]).await?;
    let long = "x".repeat(300_000);
    let scissors = "------------------------ >8 ------------------------";
    let message = format!(
        "K-1: One\n\nPrometheon-Session-Head: {forged}\n# {scissors}\n% {scissors}\n& {scissors}\n@ {scissors}\nnul\u{0}here\n{long}",
        forged = "f".repeat(40)
    );
    let req = DeliverRequest {
        delivery_id: DeliveryId::new("dlv_1"),
        repo: fx.repo.clone(),
        session_branch: fx.session.clone(),
        target_branch: "main".to_owned(),
        message,
        author_mode: CommitAuthorMode::KeepAgentName,
        session_id: Some(SessionId::new("ses_delivery")),
    };
    let DeliveryOutcome::Delivered { delivered_head, .. } = fx.driver.deliver(&req).await? else {
        return Err("not delivered".into());
    };
    let session = fx.head(&fx.session).await?;
    let format = "--format=%(trailers:key=Prometheon-Session-Head,valueonly)";
    let read = git(&fx.repo, &["log", "-1", format, &delivered_head]).await?;
    assert_eq!(read.trim(), session);
    let body = git(&fx.repo, &["log", "-1", "--format=%B", &delivered_head]).await?;
    assert!(
        body.starts_with("K-1: One\n"),
        "{}",
        &body[..80.min(body.len())]
    );
    for mark in ["#", "%", "&", "@"] {
        assert!(body.contains(&format!("\n  {mark} ----")), "{body:.300}");
    }
    let raw = Command::new("git")
        .arg("-C")
        .arg(&fx.repo)
        .args(["cat-file", "commit", &delivered_head])
        .output()
        .await?;
    assert!(
        raw.stdout.ends_with(b"\n"),
        "the message ends with a newline"
    );
    assert!(
        body.contains("nulhere") && body.len() < 20_000,
        "{}",
        body.len()
    );
    Ok(())
}

/// After a squash, the session and its target last met at the session tip the squash recorded:
/// bringing the target in merges from there, so a line the session changed again is no false
/// conflict and a file it deleted after delivering it stays deleted, there and on the next
/// delivery.
#[tokio::test]
async fn after_a_squash_the_target_is_brought_in_from_the_delivered_tip() -> TestResult {
    if !in_isolated_home("after_a_squash_the_target_is_brought_in_from_the_delivered_tip").await? {
        return Ok(());
    }
    let fx = Fixture::new().await?;
    let DeliveryOutcome::Delivered { .. } = fx.deliver("main").await? else {
        return Err("not delivered".into());
    };
    fx.commit_on(&fx.session, &[("a.txt", "AGAIN\n2\n3\n")], "again")
        .await?;
    fx.on_session(&["rm", "-q", "b.txt"]).await?;
    let user = commit(&fx.repo, &[("u.txt", "user\n")], "user work").await?;
    let before = fx.head(&fx.session).await?;
    let outcome = fx
        .driver
        .bring_target_in(&fx.repo, &fx.session_branch(), "Bring main in")
        .await?;
    let MergeOutcome::Merged { commit: merged } = outcome else {
        return Err(format!("a false conflict: {outcome:?}").into());
    };
    let parents = git(&fx.repo, &["show", "-s", "--format=%P", &merged]).await?;
    assert_eq!(parents, format!("{before} {user}"));
    let listed = git(&fx.repo, &["ls-tree", "--name-only", &merged]).await?;
    assert_eq!(listed, ".gitignore\na.txt\nbuild.log\nu.txt");
    let a = git(&fx.repo, &["show", &format!("{merged}:a.txt")]).await?;
    assert_eq!(a, "AGAIN\n2\n3");
    let DeliveryOutcome::Delivered { delivered_head, .. } = fx.deliver("main").await? else {
        return Err("not delivered again".into());
    };
    let listed = git(&fx.repo, &["ls-tree", "--name-only", "main"]).await?;
    assert_eq!(listed, ".gitignore\na.txt\nbuild.log\nu.txt");
    assert_eq!(git(&fx.repo, &["rev-parse", "main^"]).await?, user);
    assert_eq!(delivered_head, fx.head("main").await?);
    Ok(())
}

/// After a squash, a real conflict bringing the target in leaves the meeting branch for the fix
/// card: the target's files, merged by Git from the tip the squash recorded, so the card's own
/// `git merge` conflicts only where the work really does and a deleted file stays deleted.
#[tokio::test]
async fn after_a_squash_a_fix_card_merges_the_target_as_the_session_last_met_it() -> TestResult {
    if !in_isolated_home("after_a_squash_a_fix_card_merges_the_target_as_the_session_last_met_it")
        .await?
    {
        return Ok(());
    }
    let fx = Fixture::new().await?;
    let DeliveryOutcome::Delivered { .. } = fx.deliver("main").await? else {
        return Err("not delivered".into());
    };
    fx.commit_on(&fx.session, &[("a.txt", "AGAIN\n2\n3\n")], "again")
        .await?;
    fx.on_session(&["rm", "-q", "b.txt"]).await?;
    let theirs = commit(&fx.repo, &[("a.txt", "theirs\n2\n3\n")], "their edit").await?;
    let outcome = fx
        .driver
        .bring_target_in(&fx.repo, &fx.session_branch(), "Bring main in")
        .await?;
    let conflict = MergeOutcome::Conflict {
        files: vec!["a.txt".to_owned()],
    };
    assert_eq!(outcome, conflict);
    let meeting = flow_contracts::meeting_branch_name(&fx.session).ok_or("no name")?;
    let parents = git(&fx.repo, &["show", "-s", "--format=%P", &meeting]).await?;
    assert!(parents.starts_with(&format!("{theirs} ")), "{parents}");
    let tree = |rev: &str| format!("{rev}^{{tree}}");
    assert_eq!(
        fx.head(&tree(&meeting)).await?,
        fx.head(&tree("main")).await?
    );
    git(&fx.repo, &["switch", "-q", &fx.session]).await?;
    let merged = Command::new("git")
        .arg("-C")
        .arg(&fx.repo)
        .args(["merge", "-q", "--no-edit", &meeting])
        .output()
        .await?;
    assert_eq!(merged.status.code(), Some(1), "a real conflict");
    let unmerged = git(&fx.repo, &["diff", "--name-only", "--diff-filter=U"]).await?;
    assert_eq!(unmerged, "a.txt");
    assert!(
        !fx.repo.join("b.txt").exists(),
        "a deleted file stays deleted"
    );
    git(&fx.repo, &["merge", "--abort"]).await?;
    git(&fx.repo, &["switch", "-q", "main"]).await?;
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
    let DeliveryOutcome::Refused { reason, files } = fx.deliver("main").await? else {
        return Err("not refused".into());
    };
    assert_eq!(files, Some(vec!["out.log".to_owned()]));
    assert!(reason.contains("Git ignores out.log"), "{reason}");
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

#[tokio::test]
async fn bring_target_in_merges_the_target_as_second_parent() -> TestResult {
    if !in_isolated_home("bring_target_in_merges_the_target_as_second_parent").await? {
        return Ok(());
    }
    // (main's new commit: Some(file) or an empty one, session open in a worktree, outcome)
    let cases = [
        (Some(Some(("c.txt", "c\n"))), false, "merged"),
        (Some(None), false, "merged"),
        (Some(Some(("a.txt", "uno\n2\n3\n"))), false, "conflict"),
        (None, false, "nothing"),
        (Some(Some(("c.txt", "c\n"))), true, "refused"),
    ];
    for (main_change, open, expected) in cases {
        let fx = Fixture::new().await?;
        match main_change {
            Some(Some(file)) => drop(commit(&fx.repo, &[file], "main edit").await?),
            Some(None) => drop(git(&fx.repo, &["commit", "-q", "--allow-empty", "-m", "e"]).await?),
            None => {}
        }
        if open {
            git(&fx.repo, &["worktree", "add", "-q", "../wt", &fx.session]).await?;
        }
        let (main, before) = (fx.head("main").await?, fx.head(&fx.session).await?);
        let outcome = fx
            .driver
            .bring_target_in(&fx.repo, &fx.session_branch(), "Bring main in")
            .await;
        let after = fx.head(&fx.session).await?;
        match (expected, outcome) {
            ("merged", Ok(MergeOutcome::Merged { commit })) => {
                assert_eq!(after, commit);
                let shown = git(&fx.repo, &["show", "-s", "--format=%P|%cn|%B", &commit]).await?;
                assert_eq!(shown, format!("{before} {main}|Repo Owner|Bring main in"));
            }
            ("conflict", Ok(MergeOutcome::Conflict { files })) => {
                assert_eq!(files, vec!["a.txt".to_owned()]);
                assert_eq!(after, before);
            }
            ("nothing", Ok(MergeOutcome::NothingToMerge)) | ("refused", Err(_)) => {
                assert_eq!(after, before);
            }
            (expected, outcome) => return Err(format!("{expected}: {outcome:?}").into()),
        }
    }
    Ok(())
}

#[tokio::test]
async fn list_local_branches_leaves_out_the_app_branches() -> TestResult {
    if !in_isolated_home("list_local_branches_leaves_out_the_app_branches").await? {
        return Ok(());
    }
    let fx = Fixture::new().await?;
    fx.card("c1", "main").await?;
    git(&fx.repo, &["branch", "feature/x"]).await?;
    let names = fx.driver.list_local_branches(&fx.repo).await?;
    assert_eq!(names, ["feature/x", "main", "release"]);
    Ok(())
}

#[tokio::test]
async fn tidy_deletes_only_app_branches_the_target_contains() -> TestResult {
    if !in_isolated_home("tidy_deletes_only_app_branches_the_target_contains").await? {
        return Ok(());
    }
    let fx = Fixture::new().await?;
    let merged = fx.card("merged", &fx.session).await?;
    let open = fx.card("open", &fx.session).await?;
    let ahead = fx.card("ahead", &fx.session).await?;
    git(&fx.repo, &["worktree", "add", "-q", "../wt", &ahead]).await?;
    commit(&fx.repo.join("../wt"), &[("d.txt", "d\n")], "unmerged").await?;
    git(&fx.repo, &["worktree", "remove", "../wt"]).await?;
    git(&fx.repo, &["worktree", "add", "-q", "../wt", &open]).await?;
    assert!(matches!(
        fx.deliver("main").await?,
        DeliveryOutcome::Delivered { .. }
    ));
    let all = [&fx.session, &merged, &open, &ahead, "release"].map(str::to_owned);
    // The session branch waits while its card checkout `open` exists.
    let deleted = fx.driver.tidy_branches(&fx.repo, "main", &all).await?;
    assert_eq!(deleted, [merged]);
    git(&fx.repo, &["worktree", "remove", "../wt"]).await?;
    // A session branch that reached main only as a squash keeps its full history.
    let deleted = fx.driver.tidy_branches(&fx.repo, "main", &all).await?;
    assert_eq!(deleted, [open]);
    let left = git(&fx.repo, &["branch", "--format=%(refname:short)"]).await?;
    assert_eq!(left, format!("main\n{ahead}\n{}\nrelease", fx.session));
    // An app branch that points at a user branch is never followed: tidying it, or bringing
    // the target into it, leaves the user branch where it was.
    git(&fx.repo, &["branch", "feature", "main"]).await?;
    let link = "prometheon/session-link".to_owned();
    git(
        &fx.repo,
        &[
            "symbolic-ref",
            &format!("refs/heads/{link}"),
            "refs/heads/feature",
        ],
    )
    .await?;
    let before = fx.head("feature").await?;
    let deleted = fx
        .driver
        .tidy_branches(&fx.repo, "main", std::slice::from_ref(&link))
        .await?;
    assert!(deleted.is_empty());
    let mut linked = fx.session_branch();
    linked.name = link;
    linked.base_branch = "release".to_owned();
    assert!(
        fx.driver
            .bring_target_in(&fx.repo, &linked, "m")
            .await
            .is_err()
    );
    assert_eq!(fx.head("feature").await?, before);
    Ok(())
}

#[tokio::test]
async fn a_tidied_session_branch_is_recreated_from_the_target() -> TestResult {
    if !in_isolated_home("a_tidied_session_branch_is_recreated_from_the_target").await? {
        return Ok(());
    }
    let fx = Fixture::new().await?;
    // main holds the session branch itself (the person merged it), so tidy-up may delete it.
    git(&fx.repo, &["merge", "-q", "--ff-only", &fx.session]).await?;
    let tidy = [fx.session.clone()];
    assert_eq!(
        fx.driver.tidy_branches(&fx.repo, "main", &tidy).await?,
        tidy
    );
    let main = commit(&fx.repo, &[("c.txt", "c\n")], "later").await?;
    let sid = SessionId::new("ses_delivery");
    let again = fx
        .driver
        .ensure_session_branch(&fx.repo, &sid, "main", Some(&fx.session))
        .await?;
    assert_eq!(
        (again.name, again.head_commit),
        (fx.session.clone(), main.clone())
    );
    assert_eq!(fx.head(&fx.session).await?, main);
    Ok(())
}

fn docs_settings() -> ProjectDocumentsSettings {
    ProjectDocumentsSettings {
        sync_documents_to_repo: true,
        documents_folder_id: None,
        documents_path: "docs".to_owned(),
    }
}

fn docs(entries: &[(&str, &str)]) -> std::collections::BTreeMap<String, Vec<u8>> {
    entries
        .iter()
        .map(|(path, text)| ((*path).to_owned(), text.as_bytes().to_vec()))
        .collect()
}

#[cfg(unix)]
#[tokio::test]
async fn probe_finds_dirty_ignored_and_linked_targets() -> TestResult {
    if !in_isolated_home("probe_finds_dirty_ignored_and_linked_targets").await? {
        return Ok(());
    }
    let fx = Fixture::new().await?;
    tokio::fs::create_dir_all(fx.repo.join("docs")).await?;
    tokio::fs::create_dir_all(fx.repo.join("../elsewhere")).await?;
    tokio::fs::write(fx.repo.join("../elsewhere/x.md"), "e\n").await?;
    tokio::fs::write(fx.repo.join("../outside.md"), "o\n").await?;
    std::os::unix::fs::symlink("same.md", fx.repo.join("docs/in.md"))?;
    git(&fx.repo, &["add", "--", "docs/in.md"]).await?;
    let committed = ["same", "edited", "staged", "undone"].map(|n| (format!("docs/{n}.md"), "a\n"));
    let committed: Vec<(&str, &str)> = committed.iter().map(|(p, t)| (p.as_str(), *t)).collect();
    commit(&fx.repo, &committed, "docs").await?;
    tokio::fs::write(fx.repo.join("docs/edited.md"), "mine\n").await?;
    // Staged only, and staged then undone on disk.
    for name in ["staged", "undone"] {
        tokio::fs::write(fx.repo.join(format!("docs/{name}.md")), "b\n").await?;
        git(&fx.repo, &["add", "--", &format!("docs/{name}.md")]).await?;
    }
    tokio::fs::write(fx.repo.join("docs/undone.md"), "a\n").await?;
    tokio::fs::write(fx.repo.join("docs/notes.log"), "n\n").await?;
    std::os::unix::fs::symlink("../../outside.md", fx.repo.join("docs/out.md"))?;
    std::os::unix::fs::symlink("../../elsewhere", fx.repo.join("docs/sub"))?;
    let names = [
        "edited",
        "in",
        "late.log",
        "notes.log",
        "out",
        "same",
        "staged",
        "sub/x",
        "undone",
    ];
    let entries: Vec<(String, &str)> = names
        .iter()
        .map(|n| {
            (
                if n.contains('.') {
                    (*n).to_owned()
                } else {
                    format!("{n}.md")
                },
                "a\n",
            )
        })
        .collect();
    let session = docs(
        &entries
            .iter()
            .map(|(p, t)| (p.as_str(), *t))
            .collect::<Vec<_>>(),
    );
    let facts = probe_documents(&fx.repo, &docs_settings(), &session).await?;
    // (document, unchanged, dirty, ignored, link: None | Some(stays inside))
    let expected = [
        ("edited.md", false, true, false, None),
        ("in.md", false, false, false, Some(true)),
        // Not on disk yet, in an ignored place: still found, so the delivery is blocked.
        ("late.log", false, false, true, None),
        ("notes.log", false, false, true, None),
        ("out.md", false, true, false, Some(false)),
        ("same.md", true, false, false, None),
        ("staged.md", false, true, false, None),
        ("sub/x.md", false, true, false, Some(false)),
        ("undone.md", true, true, false, None),
    ];
    assert_eq!(facts.len(), expected.len());
    for (fact, (path, unchanged, dirty, ignored, inside)) in facts.iter().zip(expected) {
        assert_eq!(fact.path, path);
        assert_eq!(fact.repo_hash == fact.session_hash, unchanged, "{fact:?}");
        assert_eq!((fact.dirty, fact.ignored), (dirty, ignored), "{fact:?}");
        let link = fact
            .symlink_target
            .as_ref()
            .map(|t| t.starts_with(&fx.repo));
        assert_eq!(link, inside, "{fact:?}");
    }
    // A repository without commits: new files, staged or not, are dirty.
    let fresh = fx.repo.join("../fresh");
    tokio::fs::create_dir_all(fresh.join("docs")).await?;
    git(&fresh, &["init", "-q"]).await?;
    tokio::fs::write(fresh.join("docs/new.md"), "n\n").await?;
    tokio::fs::write(fresh.join("docs/added.md"), "n\n").await?;
    git(&fresh, &["add", "--", "docs/added.md"]).await?;
    let session = docs(&[("added.md", "x"), ("absent.md", "x"), ("new.md", "x")]);
    let dirty: Vec<bool> = probe_documents(&fresh, &docs_settings(), &session)
        .await?
        .iter()
        .map(|fact| fact.dirty)
        .collect();
    assert_eq!(dirty, [false, true, true]);
    // A workspace that is a subfolder of its repository: Git names paths from the root.
    let outer = fx.repo.join("../outer");
    tokio::fs::create_dir_all(outer.join("ws/docs")).await?;
    git(&outer, &["init", "-q"]).await?;
    tokio::fs::write(outer.join("ws/docs/kept.md"), "a\n").await?;
    tokio::fs::write(outer.join("ws/docs/mine.md"), "a\n").await?;
    git(&outer, &["add", "--", "ws"]).await?;
    git(
        &outer,
        &[
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "-qm",
            "ws",
        ],
    )
    .await?;
    tokio::fs::write(outer.join("ws/docs/mine.md"), "edited\n").await?;
    let session = docs(&[("kept.md", "x"), ("mine.md", "x")]);
    let dirty: Vec<bool> = probe_documents(&outer.join("ws"), &docs_settings(), &session)
        .await?
        .iter()
        .map(|fact| fact.dirty)
        .collect();
    assert_eq!(dirty, [false, true]);
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn documents_commit_on_the_session_branch_or_change_nothing() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    if !in_isolated_home("documents_commit_on_the_session_branch_or_change_nothing").await? {
        return Ok(());
    }
    // Committed (then nothing to commit again), a pre-commit hook refuses, or the session
    // branch is open in another worktree.
    for case in ["commit", "hook", "open"] {
        let fx = Fixture::new().await?;
        tokio::fs::create_dir_all(fx.repo.join("docs")).await?;
        std::os::unix::fs::symlink("../../outside.md", fx.repo.join("docs/link.md"))?;
        fx.on_session(&["add", "--", "docs/link.md"]).await?;
        tokio::fs::write(fx.repo.join("../outside.md"), "o\n").await?;
        if case == "open" {
            git(
                &fx.repo,
                &["worktree", "add", "-q", "../other", &fx.session],
            )
            .await?;
        }
        if case == "hook" {
            let hook = fx.repo.join(".git/hooks/pre-commit");
            tokio::fs::write(&hook, "#!/bin/sh\necho refused by hook >&2\nexit 1\n").await?;
            tokio::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).await?;
        }
        // A leftover of a daemon that is gone (its process id no longer runs), and one of a
        // running process: the next commit discards only the first.
        let mut ended = std::process::Command::new("true").spawn()?;
        ended.wait()?;
        let gone = fx
            .repo
            .join(format!(".git/prometheon-documents-{}-dead", ended.id()));
        let alive = fx.repo.join(".git/prometheon-documents-1-alive");
        for leftover in [&gone, &alive] {
            tokio::fs::create_dir_all(leftover).await?;
        }
        let (before, main) = (fx.head(&fx.session).await?, fx.head("main").await?);
        let status = git(&fx.repo, &["status", "--porcelain", "--ignored"]).await?;
        let documents = docs(&[("docs/spec.md", "spec\n"), ("docs/link.md", "doc\n")]);
        let branch = fx.session_branch();
        let made = fx
            .driver
            .commit_documents_to_session_branch(&fx.repo, &branch, &documents, "Docs")
            .await;
        if case != "open" {
            assert!(!gone.exists() && alive.exists(), "{case}");
        }
        if case == "hook" {
            let Err(ContractError::GitHookRejected { output, .. }) = made else {
                return Err(format!("not refused: {made:?}").into());
            };
            assert!(output.contains("refused by hook"), "{output}");
            assert_eq!(fx.head(&fx.session).await?, before);
        } else if case == "open" {
            let Err(ContractError::InvalidInput(reason)) = made else {
                return Err(format!("not refused: {made:?}").into());
            };
            assert!(reason.contains("checked out"), "{reason}");
            assert_eq!(fx.head(&fx.session).await?, before);
            let other = fx.repo.join("../other");
            assert_eq!(git(&other, &["rev-parse", "HEAD"]).await?, before);
            assert_eq!(git(&other, &["status", "--porcelain"]).await?, "");
            assert!(!tokio::fs::try_exists(other.join("docs/spec.md")).await?);
        } else {
            let commit = made?.ok_or("no commit")?;
            assert_eq!(fx.head(&fx.session).await?, commit);
            let show = |path: &str| format!("{commit}:{path}");
            assert_eq!(
                git(&fx.repo, &["show", &show("docs/spec.md")]).await?,
                "spec"
            );
            assert_eq!(
                git(&fx.repo, &["show", &show("docs/link.md")]).await?,
                "doc"
            );
            let author = git(&fx.repo, &["log", "-1", "--format=%an <%ae>", &commit]).await?;
            assert_eq!(author, "Repo Owner <owner@example.invalid>");
            let again = fx
                .driver
                .commit_documents_to_session_branch(&fx.repo, &branch, &documents, "Docs")
                .await?;
            assert_eq!(again, None);
        }
        // The link's target, the user's branch and checkout are untouched; no worktree is left.
        let outside = tokio::fs::read_to_string(fx.repo.join("../outside.md")).await?;
        assert_eq!(outside, "o\n");
        assert_eq!(fx.head("main").await?, main);
        let after = git(&fx.repo, &["status", "--porcelain", "--ignored"]).await?;
        assert_eq!(after, status);
        let worktrees = git(&fx.repo, &["worktree", "list", "--porcelain"]).await?;
        let expected = if case == "open" { 2 } else { 1 };
        assert_eq!(
            worktrees.matches("worktree ").count(),
            expected,
            "{worktrees}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_card_merge_brings_back_only_its_declared_documents() -> TestResult {
    if !in_isolated_home("a_card_merge_brings_back_only_its_declared_documents").await? {
        return Ok(());
    }
    let fx = Fixture::new().await?;
    tokio::fs::create_dir_all(fx.repo.join("docs")).await?;
    tokio::fs::write(fx.repo.join("docs/plan.md"), "plan\n").await?;
    fx.on_session(&["add", "--", "docs/plan.md"]).await?;
    let card = fx.card("C1", &fx.session).await?;
    git(&fx.repo, &["switch", "-q", &card]).await?;
    tokio::fs::create_dir_all(fx.repo.join("docs")).await?;
    let files = [
        ("docs/spec.md", "spec\n\n"),
        ("docs/scratch.md", "x\n"),
        ("code.txt", "c\n"),
    ];
    git(&fx.repo, &["rm", "-q", "--", "docs/plan.md"]).await?;
    tokio::fs::create_dir_all(fx.repo.join("docs")).await?;
    commit(&fx.repo, &files, "card work").await?;
    git(&fx.repo, &["switch", "-q", "main"]).await?;
    let req = MergeCardRequest {
        repo: fx.repo.clone(),
        session_branch: fx.session.clone(),
        card_branch: card,
        message: "Merge C1: card".to_owned(),
        author_mode: CommitAuthorMode::KeepAgentName,
        agent_name: None,
        expected_session_head: None,
        expected_card_head: None,
    };
    let MergeOutcome::Merged { commit } = fx.driver.merge_card(&req).await? else {
        return Err("not merged".into());
    };
    let declared = ["plan.md", "spec.md", "notes.md"].map(str::to_owned);
    let changed = extract_changed_documents(&fx.repo, &commit, &docs_settings(), &declared).await?;
    // Deleted, and read byte for byte (the trailing blank line kept).
    let expected = vec![
        ("plan.md".to_owned(), None),
        ("spec.md".to_owned(), Some(b"spec\n\n".to_vec())),
    ];
    assert_eq!(changed, expected);
    Ok(())
}

// ─── UNDO-01: taking a delivery back ─────────────────────────────────────────────────────────

impl Fixture {
    /// Delivers to `target` and returns the request that takes that delivery back.
    async fn delivered(&self, target: &str) -> TestResult<flow_contracts::TakeBackRequest> {
        self.delivered_as(target, CommitAuthorMode::KeepAgentName)
            .await
    }

    async fn delivered_as(
        &self,
        target: &str,
        author_mode: CommitAuthorMode,
    ) -> TestResult<flow_contracts::TakeBackRequest> {
        let DeliveryOutcome::Delivered {
            previous_head,
            delivered_head,
        } = self.deliver_as(target, author_mode).await?
        else {
            return Err("not delivered".into());
        };
        let record = flow_contracts::DeliveryRecord {
            delivery_id: DeliveryId::new("dlv_1"),
            repo: self.repo.clone(),
            target_branch: target.to_owned(),
            previous_head,
            delivered_head,
            delivered_at_utc_ms: 1,
            session_id: None,
            folder_id: None,
            cards: Some(vec![flow_contracts::CardId::new("crd_1")]),
            change_sets: None,
            identity_source: None,
            taken_back: None,
        };
        let session_branch = self.session.clone();
        let message = "Take back delivery".to_owned();
        Ok(flow_contracts::TakeBackRequest {
            record,
            session_branch,
            message,
        })
    }
}

#[tokio::test]
async fn take_back_reverts_target_and_session_once_for_a_squash_or_a_merge() -> TestResult {
    if !in_isolated_home("take_back_reverts_target_and_session_once_for_a_squash_or_a_merge")
        .await?
    {
        return Ok(());
    }
    use flow_contracts::{TakeBackBlocked, TakeBackOutcome};
    // `main` is open in the user's checkout and fast-forwards to the session's work;
    // `release` is not open and moved, so it gets a merge commit, or a squash commit.
    let cases = [
        ("main", CommitAuthorMode::KeepAgentName),
        ("release", CommitAuthorMode::KeepAgentName),
        ("release", CommitAuthorMode::UseGitConfig),
    ];
    for (target, mode) in cases {
        let fx = Fixture::new().await?;
        if target == "release" {
            git(&fx.repo, &["switch", "-q", "release"]).await?;
            commit(&fx.repo, &[("c.txt", "c\n")], "release fix").await?;
            git(&fx.repo, &["switch", "-q", "main"]).await?;
        }
        let base_tree = git(&fx.repo, &["rev-parse", "main^{tree}"]).await?;
        let req = fx.delivered_as(target, mode).await?;
        let (target_head, session_head) = (fx.head(target).await?, fx.head(&fx.session).await?);
        let parents = git(&fx.repo, &["log", "-1", "--format=%P", &target_head]).await?;
        // Every delivery is one squash commit: the target its only parent.
        assert_eq!(parents.split(' ').count(), 1, "{target} {mode:?}");
        let preview = fx.driver.preview_take_back(&req).await?;
        assert_eq!(preview.blocked, None, "{target}");
        let paths: Vec<&str> = preview.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["a.txt", "b.txt", "build.log"], "{target}");
        // A squash delivers one new commit; the session's own commits never come along.
        let delivered = &req.record.delivered_head;
        assert_eq!(preview.commits, std::slice::from_ref(delivered), "{target}");
        assert_eq!(preview.cards.len(), 1);

        let TakeBackOutcome::TakenBack { revert_commit } = fx.driver.take_back(&req).await? else {
            return Err(format!("{target}: not taken back").into());
        };
        // One new commit on top of each branch, as the repository's identity, each back at the
        // tree before the delivery; the open checkout of `main` follows its branch. Both take
        // one shared base as their second parent: the code before the delivery, as a child of
        // the session tip the squash recorded.
        let session_revert = fx.head(&fx.session).await?;
        let previous_tree = format!("{}^{{tree}}", req.record.previous_head);
        let previous_tree = git(&fx.repo, &["rev-parse", &previous_tree]).await?;
        let base = git(&fx.repo, &["rev-parse", &format!("{revert_commit}^2")]).await?;
        let shown = git(&fx.repo, &["log", "-1", "--format=%P|%T", &base]).await?;
        assert_eq!(shown, format!("{session_head}|{base_tree}"), "{target}");
        let base = format!(" {base}");
        for (commit, parent, tree) in [
            (&revert_commit, &target_head, &previous_tree),
            (&session_revert, &session_head, &base_tree),
        ] {
            let shown = git(&fx.repo, &["log", "-1", "--format=%P|%T|%an|%cn", commit]).await?;
            assert_eq!(
                shown,
                format!("{parent}{base}|{tree}|Repo Owner|Repo Owner"),
                "{target}"
            );
        }
        assert_eq!(fx.head(target).await?, revert_commit);
        assert!(!fx.repo.join("b.txt").exists());
        assert_eq!(git(&fx.repo, &["status", "--porcelain"]).await?, "");

        let again = fx.driver.take_back(&req).await?;
        let already = TakeBackOutcome::AlreadyTakenBack {
            revert_commit: revert_commit.clone(),
        };
        assert_eq!(again, already);
        let preview = fx.driver.preview_take_back(&req).await?;
        let blocked = TakeBackBlocked::AlreadyTakenBack { revert_commit };
        assert_eq!(preview.blocked, Some(blocked));
    }
    Ok(())
}

/// A take-back that stopped after the target's revert and before the session branch's: taking
/// it back again gives the session branch the same revert, once.
#[tokio::test]
async fn a_retried_take_back_reverts_the_session_branch_it_missed() -> TestResult {
    if !in_isolated_home("a_retried_take_back_reverts_the_session_branch_it_missed").await? {
        return Ok(());
    }
    use flow_contracts::TakeBackOutcome;
    let fx = Fixture::new().await?;
    let base_tree = git(&fx.repo, &["rev-parse", "main^{tree}"]).await?;
    let req = fx.delivered("main").await?;
    let session_head = fx.head(&fx.session).await?;
    let TakeBackOutcome::TakenBack { revert_commit } = fx.driver.take_back(&req).await? else {
        return Err("not taken back".into());
    };
    let full = format!("refs/heads/{}", fx.session);
    let reverted = fx.head(&fx.session).await?;
    git(&fx.repo, &["update-ref", &full, &session_head, &reverted]).await?;
    let target = revert_commit.clone();
    let already = TakeBackOutcome::AlreadyTakenBack { revert_commit };
    assert_eq!(fx.driver.take_back(&req).await?, already);
    let fixed = fx.head(&fx.session).await?;
    let shown = git(&fx.repo, &["log", "-1", "--format=%P|%T", &fixed]).await?;
    let base = git(&fx.repo, &["rev-parse", &format!("{target}^2")]).await?;
    assert_eq!(shown, format!("{session_head} {base}|{base_tree}"));
    assert_eq!(fx.driver.take_back(&req).await?, already);
    assert_eq!(fx.head(&fx.session).await?, fixed);
    assert_eq!(fx.head("main").await?, target);
    Ok(())
}

/// EPC009-FIX: after a take-back, the cards redo the same lines and the session delivers
/// again. The redone work reaches the target, so does session work that was never delivered,
/// the user's own commit made on the target after the first delivery stays as it is, and the
/// delivered work that was not redone stays removed: after a fast-forward, a merge and a squash.
#[tokio::test]
async fn a_redelivery_after_a_take_back_brings_the_redone_work_and_keeps_the_users() -> TestResult {
    if !in_isolated_home(
        "a_redelivery_after_a_take_back_brings_the_redone_work_and_keeps_the_users",
    )
    .await?
    {
        return Ok(());
    }
    use flow_contracts::TakeBackOutcome;
    let cases = [
        ("main", CommitAuthorMode::KeepAgentName),
        ("release", CommitAuthorMode::KeepAgentName),
        ("release", CommitAuthorMode::UseGitConfig),
    ];
    for (target, mode) in cases {
        let fx = Fixture::new().await?;
        if target == "release" {
            fx.commit_on("release", &[("c.txt", "c\n")], "release fix")
                .await?;
        }
        let req = fx.delivered_as(target, mode).await?;
        let session = fx.session.clone();
        // A card done after the delivery, not delivered; the user's own commit on the target.
        fx.commit_on(&session, &[("d.txt", "undelivered\n")], "card two")
            .await?;
        fx.commit_on(target, &[("u.txt", "user\n")], "user work")
            .await?;
        let user_commit = fx.head(target).await?;
        let TakeBackOutcome::TakenBack { .. } = fx.driver.take_back(&req).await? else {
            return Err(format!("{target} {mode:?}: not taken back").into());
        };
        let redone = [("a.txt", "one\n2\n3\n"), ("b.txt", "b\n")];
        fx.commit_on(&session, &redone, "card one again").await?;
        let DeliveryOutcome::Delivered {
            previous_head,
            delivered_head,
        } = fx.deliver_as(target, mode).await?
        else {
            return Err(format!("{target} {mode:?}: not delivered again").into());
        };
        assert_ne!(previous_head, delivered_head, "{target} {mode:?}");
        let mut expected = vec![
            ("a.txt", "one\n2\n3\n"),
            ("b.txt", "b\n"),
            ("d.txt", "undelivered\n"),
            ("u.txt", "user\n"),
        ];
        if target == "release" {
            expected.push(("c.txt", "c\n"));
        }
        for (path, text) in expected {
            let shown = git(&fx.repo, &["show", &format!("{target}:{path}")]).await?;
            assert_eq!(format!("{shown}\n"), text, "{target} {mode:?} {path}");
        }
        let ls = git(&fx.repo, &["ls-tree", "--name-only", target]).await?;
        assert!(!ls.lines().any(|p| p == "build.log"), "{target} {mode:?}");
        git(
            &fx.repo,
            &["merge-base", "--is-ancestor", &user_commit, target],
        )
        .await?;
        let diff = ["diff", "--name-only", &user_commit, target, "--", "u.txt"];
        assert_eq!(git(&fx.repo, &diff).await?, "", "{target} {mode:?}");
    }
    Ok(())
}

/// EPC009-FIX: a session branch a tidy-up deleted gets no revert; the target is taken back
/// alone, with one parent.
#[tokio::test]
async fn a_take_back_without_the_session_branch_reverts_the_target_alone() -> TestResult {
    if !in_isolated_home("a_take_back_without_the_session_branch_reverts_the_target_alone").await? {
        return Ok(());
    }
    use flow_contracts::TakeBackOutcome;
    let fx = Fixture::new().await?;
    let base_tree = git(&fx.repo, &["rev-parse", "main^{tree}"]).await?;
    let req = fx.delivered("main").await?;
    let delivered = fx.head("main").await?;
    git(&fx.repo, &["branch", "-q", "-D", &fx.session]).await?;
    let preview = fx.driver.preview_take_back(&req).await?;
    assert_eq!(preview.blocked, None);
    let TakeBackOutcome::TakenBack { revert_commit } = fx.driver.take_back(&req).await? else {
        return Err("not taken back".into());
    };
    let shown = git(&fx.repo, &["log", "-1", "--format=%P|%T", &revert_commit]).await?;
    assert_eq!(shown, format!("{delivered}|{base_tree}"));
    assert_eq!(fx.head("main").await?, revert_commit);
    let already = TakeBackOutcome::AlreadyTakenBack { revert_commit };
    assert_eq!(fx.driver.take_back(&req).await?, already);
    Ok(())
}

/// EPC009-FIX: putting a second card back asks for the first delivery's session revert again.
/// However many commits the session branch has gained since (here more than 200), the revert
/// it holds is found and no second one is written: the work redone since stays. After a
/// fast-forward (the shared base tells) and after a squash (its trailer tells).
#[tokio::test]
async fn a_session_revert_is_written_once_however_long_the_session_branch_grows() -> TestResult {
    if !in_isolated_home("a_session_revert_is_written_once_however_long_the_session_branch_grows")
        .await?
    {
        return Ok(());
    }
    use flow_contracts::{TakeBackOutcome, TakenBackMark};
    let cases = [
        ("main", CommitAuthorMode::KeepAgentName),
        ("release", CommitAuthorMode::UseGitConfig),
    ];
    for (target, mode) in cases {
        let fx = Fixture::new().await?;
        if target == "release" {
            fx.commit_on("release", &[("c.txt", "c\n")], "release fix")
                .await?;
        }
        let mut req = fx.delivered_as(target, mode).await?;
        let TakeBackOutcome::TakenBack { revert_commit } = fx.driver.take_back(&req).await? else {
            return Err(format!("{target} {mode:?}: not taken back").into());
        };
        req.record.taken_back = Some(TakenBackMark {
            revert_commit: revert_commit.clone(),
            taken_back_at_utc_ms: 2,
        });
        let session = fx.session.clone();
        let redone = [("a.txt", "one\n2\n3\n"), ("b.txt", "b\n")];
        fx.commit_on(&session, &redone, "card one again").await?;
        let start = fx.head(&session).await?;
        let mut head = start.clone();
        for n in 0..210 {
            let tree = format!("{head}^{{tree}}");
            let message = format!("later work {n}");
            let args = [
                "commit-tree",
                tree.as_str(),
                "-p",
                head.as_str(),
                "-m",
                &message,
            ];
            head = git(&fx.repo, &args).await?;
        }
        let full = format!("refs/heads/{session}");
        git(&fx.repo, &["update-ref", &full, &head, &start]).await?;

        let already = TakeBackOutcome::AlreadyTakenBack { revert_commit };
        assert_eq!(
            fx.driver.take_back(&req).await?,
            already,
            "{target} {mode:?}"
        );
        assert_eq!(fx.head(&session).await?, head, "{target} {mode:?}");
        let shown = git(&fx.repo, &["show", &format!("{session}:a.txt")]).await?;
        assert_eq!(shown, "one\n2\n3", "{target} {mode:?}");
    }
    Ok(())
}

/// EPC009-FIX: the target was brought into the session, and the user merged an older session
/// commit into `main` by hand, so the delivery's previous head and session commit have two
/// merge bases. The shared base holds the merge of both, and a redelivery after the take-back
/// brings the redone work while the user's work stays.
#[tokio::test]
async fn a_take_back_after_the_target_was_brought_in_bases_on_every_merge_base() -> TestResult {
    if !in_isolated_home("a_take_back_after_the_target_was_brought_in_bases_on_every_merge_base")
        .await?
    {
        return Ok(());
    }
    use flow_contracts::TakeBackOutcome;
    let fx = Fixture::new().await?;
    let session = fx.session.clone();
    let first = fx.head(&session).await?;
    commit(&fx.repo, &[("c.txt", "c\n")], "user work").await?;
    let brought = fx
        .driver
        .bring_target_in(&fx.repo, &fx.session_branch(), "Bring main in")
        .await?;
    assert!(
        matches!(brought, MergeOutcome::Merged { .. }),
        "{brought:?}"
    );
    let merged_in = fx.head(&session).await?;
    git(
        &fx.repo,
        &["merge", "-q", "--no-ff", "-m", "user merge", &first],
    )
    .await?;
    fx.commit_on(&session, &[("d.txt", "d\n")], "card two")
        .await?;
    let req = fx.delivered("main").await?;
    let (previous, delivered) = (&req.record.previous_head, &req.record.delivered_head);
    // The squash recorded the session tip it brought.
    let brought_commit = fx.head(&session).await?;
    let trailer = [
        "log",
        "-1",
        "--format=%(trailers:key=Prometheon-Session-Head,valueonly)",
    ];
    let recorded = git(&fx.repo, &[&trailer[..], &[delivered.as_str()]].concat()).await?;
    assert_eq!(recorded, brought_commit);
    let bases = git(
        &fx.repo,
        &["merge-base", "--all", previous, &brought_commit],
    )
    .await?;
    assert_eq!(bases.lines().count(), 2, "{bases}");

    let TakeBackOutcome::TakenBack { revert_commit } = fx.driver.take_back(&req).await? else {
        return Err("not taken back".into());
    };
    let base = git(&fx.repo, &["rev-parse", &format!("{revert_commit}^2")]).await?;
    let shown = git(&fx.repo, &["log", "-1", "--format=%P|%T", &base]).await?;
    let tree = git(&fx.repo, &["rev-parse", &format!("{merged_in}^{{tree}}")]).await?;
    assert_eq!(shown, format!("{brought_commit}|{tree}"));
    assert!(
        git(&fx.repo, &["ls-tree", "--name-only", "main"])
            .await?
            .lines()
            .all(|p| p != "d.txt")
    );

    fx.commit_on(&session, &[("d.txt", "d\n")], "card two again")
        .await?;
    let DeliveryOutcome::Delivered { .. } = fx.deliver("main").await? else {
        return Err("not delivered again".into());
    };
    for (path, text) in [
        ("d.txt", "d"),
        ("c.txt", "c"),
        ("a.txt", "one\n2\n3"),
        ("b.txt", "b"),
    ] {
        let shown = git(&fx.repo, &["show", &format!("main:{path}")]).await?;
        assert_eq!(shown, text, "{path}");
    }
    Ok(())
}

impl Fixture {
    /// Commits `files` on `branch`, then opens `main` again.
    async fn commit_on(&self, branch: &str, files: &[(&str, &str)], message: &str) -> TestResult {
        git(&self.repo, &["switch", "-q", branch]).await?;
        commit(&self.repo, files, message).await?;
        git(&self.repo, &["switch", "-q", "main"]).await?;
        Ok(())
    }
}

/// Two squash deliveries, the second taken back: the shared base is where the first reached the
/// target, so delivering again keeps the person's later edit of a line the first delivered and
/// a file the first delivered that the session deleted again stays gone.
#[tokio::test]
async fn a_second_take_back_meets_where_the_first_delivery_reached_the_target() -> TestResult {
    if !in_isolated_home("a_second_take_back_meets_where_the_first_delivery_reached_the_target")
        .await?
    {
        return Ok(());
    }
    let fx = Fixture::new().await?;
    let DeliveryOutcome::Delivered { .. } = fx.deliver("main").await? else {
        return Err("first delivery".into());
    };
    fx.on_session(&["rm", "-q", "b.txt"]).await?;
    fx.commit_on(&fx.session, &[("c.txt", "c\n")], "c").await?;
    let req = fx.delivered("main").await?;
    let flow_contracts::TakeBackOutcome::TakenBack { .. } = fx.driver.take_back(&req).await? else {
        return Err("not taken back".into());
    };
    let show = |rev: &str| format!("main:{rev}");
    assert_eq!(git(&fx.repo, &["show", &show("b.txt")]).await?, "b");
    commit(&fx.repo, &[("a.txt", "mine\n2\n3\n")], "mine").await?;
    fx.on_session(&["rm", "-q", "b.txt"]).await?;
    let outcome = fx.deliver("main").await?;
    let DeliveryOutcome::Delivered { .. } = outcome else {
        return Err(format!("a false conflict: {outcome:?}").into());
    };
    assert_eq!(
        git(&fx.repo, &["show", &show("a.txt")]).await?,
        "mine\n2\n3"
    );
    let listed = git(&fx.repo, &["ls-tree", "--name-only", "main"]).await?;
    assert_eq!(listed, ".gitignore\na.txt\nbuild.log");
    Ok(())
}

#[tokio::test]
async fn take_back_refuses_and_moves_nothing() -> TestResult {
    if !in_isolated_home("take_back_refuses_and_moves_nothing").await? {
        return Ok(());
    }
    use flow_contracts::TakeBackOutcome;
    let cases = ["dirty", "later commit", "session open", "inside a repo"];
    for case in cases {
        let fx = Fixture::new().await?;
        let mut req = fx.delivered("main").await?;
        let mut expected_files = Vec::new();
        match case {
            "dirty" => {
                tokio::fs::write(fx.repo.join("b.txt"), "mine\n").await?;
                expected_files = vec!["b.txt".to_owned()];
            }
            "later commit" => {
                commit(&fx.repo, &[("a.txt", "uno\n2\n3\n")], "main edit").await?;
            }
            "session open" => {
                let wt = fx._tmp.path().join("wt");
                let wt = wt.to_str().ok_or("path")?;
                git(&fx.repo, &["worktree", "add", "-q", wt, &fx.session]).await?;
            }
            _ => {
                tokio::fs::create_dir_all(fx.repo.join("sub")).await?;
                req.record.repo = fx.repo.join("sub");
            }
        }
        let heads = (fx.head("main").await?, fx.head(&fx.session).await?);
        let outcome = fx.driver.take_back(&req).await?;
        match (case, outcome) {
            ("later commit", TakeBackOutcome::Conflict { files }) => assert_eq!(files, ["a.txt"]),
            (_, TakeBackOutcome::Refused { files, .. }) if case != "later commit" => {
                assert_eq!(files, expected_files, "{case}");
            }
            (_, other) => return Err(format!("{case}: {other:?}").into()),
        }
        let after = (fx.head("main").await?, fx.head(&fx.session).await?);
        assert_eq!(after, heads, "{case}");
    }
    Ok(())
}

#[tokio::test]
async fn a_forged_take_back_trailer_does_not_count_and_the_real_one_does() -> TestResult {
    if !in_isolated_home("a_forged_take_back_trailer_does_not_count_and_the_real_one_does").await? {
        return Ok(());
    }
    use flow_contracts::{TakeBackBlocked, TakeBackOutcome};
    let fx = Fixture::new().await?;
    let req = fx.delivered("main").await?;
    // Commits that reach `main` after the delivery and name it: one in the body of the
    // message, one as a trailer, as an agent's commits delivered with a later card would.
    let forged = [
        "agent work\n\nPrometheon-Take-Back: dlv_1\n\nmore words",
        "agent work\n\nPrometheon-Take-Back: dlv_1",
    ];
    for (n, message) in forged.iter().enumerate() {
        let file = format!("c{n}.txt");
        commit(&fx.repo, &[(file.as_str(), "c\n")], message).await?;
    }
    let preview = fx.driver.preview_take_back(&req).await?;
    assert_eq!(preview.blocked, None);
    let TakeBackOutcome::TakenBack { revert_commit } = fx.driver.take_back(&req).await? else {
        return Err("not taken back".into());
    };
    let preview = fx.driver.preview_take_back(&req).await?;
    let blocked = TakeBackBlocked::AlreadyTakenBack { revert_commit };
    assert_eq!(preview.blocked, Some(blocked));
    Ok(())
}

#[tokio::test]
async fn a_symbolic_target_is_refused_and_moves_nothing() -> TestResult {
    if !in_isolated_home("a_symbolic_target_is_refused_and_moves_nothing").await? {
        return Ok(());
    }
    use flow_contracts::TakeBackOutcome;
    let fx = Fixture::new().await?;
    // `alias` points at `main`, which the user's checkout has open.
    git(
        &fx.repo,
        &["symbolic-ref", "refs/heads/alias", "refs/heads/main"],
    )
    .await?;
    let heads = (fx.head("main").await?, fx.head(&fx.session).await?);
    let outcome = fx.deliver("alias").await?;
    assert!(
        matches!(outcome, DeliveryOutcome::Refused { .. }),
        "{outcome:?}"
    );
    assert_eq!((fx.head("main").await?, fx.head(&fx.session).await?), heads);
    let alias = git(&fx.repo, &["symbolic-ref", "refs/heads/alias"]).await?;
    assert_eq!(alias, "refs/heads/main");

    let mut req = fx.delivered("main").await?;
    req.record.target_branch = "alias".to_owned();
    let heads = (fx.head("main").await?, fx.head(&fx.session).await?);
    let outcome = fx.driver.take_back(&req).await?;
    assert!(
        matches!(outcome, TakeBackOutcome::Refused { .. }),
        "{outcome:?}"
    );
    assert_eq!((fx.head("main").await?, fx.head(&fx.session).await?), heads);
    Ok(())
}

/// FIRST-02: deleting a card branch is a compare-and-swap on the head the caller counted, and
/// only of an app branch that no checkout has open and that is no symbolic ref; a branch that
/// is already gone is fine. A worktree whose folder is gone is forgotten alone.
#[tokio::test]
async fn delete_card_branch_refuses_all_but_our_unopened_unmoved_card_branch() -> TestResult {
    use flow_git_cas::delivery::CardBranchDeletion as Del;
    if !in_isolated_home("delete_card_branch_refuses_all_but_our_unopened_unmoved_card_branch")
        .await?
    {
        return Ok(());
    }
    let fx = Fixture::new().await?;
    let main = fx.head("main").await?;
    let (d, repo) = (&fx.driver, fx.repo.as_path());
    assert!(d.delete_card_branch(repo, "main", &main).await.is_err());
    git(
        repo,
        &["symbolic-ref", "refs/heads/prometheon/x", "refs/heads/main"],
    )
    .await?;
    assert!(
        d.delete_card_branch(repo, "prometheon/x", &main)
            .await
            .is_err()
    );
    assert_eq!(fx.head("main").await?, main);
    // Open in a worktree: refused while it is, forgotten alone once its folder is gone.
    let open = fx.card("open", &fx.session).await?;
    let other = fx.card("other", &fx.session).await?;
    let (wt, wt2) = (fx.repo.join("../wt"), fx.repo.join("../wt2"));
    git(repo, &["worktree", "add", "-q", "../wt", &open]).await?;
    git(repo, &["worktree", "add", "-q", "../wt2", &other]).await?;
    let head = fx.head(&open).await?;
    assert!(d.delete_card_branch(repo, &open, &head).await.is_err());
    tokio::fs::remove_dir_all(&wt).await?;
    tokio::fs::remove_dir_all(&wt2).await?;
    assert!(!d.forget_missing_worktree(repo, &wt, &other).await?);
    assert!(d.forget_missing_worktree(repo, &wt, &open).await?);
    let listed = git(repo, &["worktree", "list", "--porcelain"]).await?;
    assert!(listed.contains(&format!("refs/heads/{other}")), "{listed}");
    // Moved since it was counted: left as it is.
    let moved = fx.card("moved", &fx.session).await?;
    let counted = main.clone();
    assert_eq!(
        d.delete_card_branch(repo, &moved, &counted).await?,
        Del::Moved
    );
    assert_eq!(fx.head(&moved).await?, fx.head(&fx.session).await?);
    assert_eq!(
        d.delete_card_branch(repo, &open, &head).await?,
        Del::Deleted
    );
    assert_eq!(d.delete_card_branch(repo, &open, &head).await?, Del::Gone);
    Ok(())
}

/// W7-RETEST: the session branch is brought into a card's own branch, open in its checkout. The
/// merge commit has the card head first and the session head second as parents; the checkout
/// follows it and keeps its untracked and ignored files; asked again, the card is up to date.
/// After the card's own squash with nothing else landed, the merge changes no file: no commit. A
/// conflict, and a tracked file changed in the checkout where the merge writes, change nothing.
#[tokio::test]
async fn the_session_branch_is_brought_into_a_card_for_its_retest() -> TestResult {
    if !in_isolated_home("the_session_branch_is_brought_into_a_card_for_its_retest").await? {
        return Ok(());
    }
    let fx = Fixture::new().await?;
    let forked = fx.head(&fx.session).await?;
    let open = |code: &str| fx._tmp.path().join(format!("wt-{code}"));
    let card = fx.card("K-2", &forked).await?;
    let wt = open("K-2");
    git(
        &fx.repo,
        &["worktree", "add", "-q", wt.to_str().ok_or("path")?, &card],
    )
    .await?;
    let card_head = commit(&wt, &[("two.txt", "two\n")], "K-2 work").await?;
    fx.commit_on(&fx.session, &[("one.txt", "one\n")], "K-1: One")
        .await?;
    let landed = fx.head(&fx.session).await?;
    tokio::fs::write(wt.join("notes.txt"), "mine\n").await?;
    tokio::fs::write(wt.join("test.log"), "report\n").await?;
    let req = |branch: &str, mode, session: &str, card: &str| BringSessionInRequest {
        repo: fx.repo.clone(),
        session_branch: fx.session.clone(),
        card_branch: branch.to_owned(),
        author_mode: mode,
        message: "Bring K-1 into K-2".to_owned(),
        expected_session_head: Some(session.to_owned()),
        expected_card_head: Some(card.to_owned()),
    };
    let keep = CommitAuthorMode::KeepAgentName;
    let brought = fx
        .driver
        .bring_session_in(&req(&card, keep, &landed, &card_head))
        .await?;
    let BringInOutcome::Brought { commit: merged } = brought else {
        return Err(format!("not brought in: {brought:?}").into());
    };
    let parents = git(&fx.repo, &["show", "-s", "--format=%P", &merged]).await?;
    assert_eq!(parents, format!("{card_head} {landed}"));
    assert_eq!(git(&wt, &["rev-parse", "HEAD"]).await?, merged);
    assert_eq!(
        tokio::fs::read_to_string(wt.join("one.txt")).await?,
        "one\n"
    );
    assert_eq!(
        tokio::fs::read_to_string(wt.join("notes.txt")).await?,
        "mine\n"
    );
    assert_eq!(
        tokio::fs::read_to_string(wt.join("test.log")).await?,
        "report\n"
    );
    let again = fx
        .driver
        .bring_session_in(&req(&card, keep, &landed, &merged))
        .await?;
    assert_eq!(again, BringInOutcome::UpToDate);
    // A head that moved since it was read is refused, and nothing moves.
    let stale = fx
        .driver
        .bring_session_in(&req(&card, keep, &forked, &merged))
        .await;
    assert!(
        matches!(stale, Err(ContractError::InvalidInput(_))),
        "{stale:?}"
    );

    // The card squashed in, nothing else landed: nothing to bring in.
    let squash = CommitAuthorMode::UseGitConfig;
    let merge = MergeCardRequest {
        repo: fx.repo.clone(),
        session_branch: fx.session.clone(),
        card_branch: card.clone(),
        message: "K-2: Two".to_owned(),
        author_mode: squash,
        agent_name: None,
        expected_session_head: Some(landed.clone()),
        expected_card_head: None,
    };
    let MergeOutcome::Merged { commit: squashed } = fx.driver.merge_card(&merge).await? else {
        return Err("not squashed".into());
    };
    let own = fx
        .driver
        .bring_session_in(&req(&card, squash, &squashed, &merged))
        .await?;
    assert_eq!(own, BringInOutcome::Unchanged);
    assert_eq!(fx.head(&card).await?, merged);

    // A conflict names its files; the card and its checkout stay.
    let k3 = fx.card("K-3", &forked).await?;
    let wt3 = open("K-3");
    git(
        &fx.repo,
        &["worktree", "add", "-q", wt3.to_str().ok_or("path")?, &k3],
    )
    .await?;
    let k3_head = commit(&wt3, &[("one.txt", "mine\n")], "K-3 work").await?;
    let clash = fx
        .driver
        .bring_session_in(&req(&k3, keep, &squashed, &k3_head))
        .await?;
    let conflict = BringInOutcome::Conflict {
        files: vec!["one.txt".to_owned()],
    };
    assert_eq!(clash, conflict);
    assert_eq!(fx.head(&k3).await?, k3_head);
    assert_eq!(git(&wt3, &["rev-parse", "HEAD"]).await?, k3_head);

    // A tracked file changed in the checkout where the merge writes is in the way.
    fx.commit_on(&fx.session, &[("b.txt", "landed\n")], "K-5: Five")
        .await?;
    let now = fx.head(&fx.session).await?;
    let k4 = fx.card("K-4", &forked).await?;
    let wt4 = open("K-4");
    git(
        &fx.repo,
        &["worktree", "add", "-q", wt4.to_str().ok_or("path")?, &k4],
    )
    .await?;
    let k4_head = commit(&wt4, &[("four.txt", "four\n")], "K-4 work").await?;
    tokio::fs::write(wt4.join("b.txt"), "editing\n").await?;
    let blocked = fx
        .driver
        .bring_session_in(&req(&k4, keep, &now, &k4_head))
        .await?;
    let in_the_way = BringInOutcome::InTheWay {
        files: vec!["b.txt".to_owned()],
    };
    assert_eq!(blocked, in_the_way);
    assert_eq!(fx.head(&k4).await?, k4_head);
    assert_eq!(
        tokio::fs::read_to_string(wt4.join("b.txt")).await?,
        "editing\n"
    );
    Ok(())
}
