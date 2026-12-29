#![forbid(unsafe_code)]

//! CHANGES-03: the Git reads of a change set (`commits_between`, `brought_commit`) and the diff a
//! record keeps (`card_diff_within` with the change set limits), on temporary repositories. After
//! every read HEAD, the index, the working tree and every ref are what they were, and no read
//! reached for the repository's remote. Every test runs in a child process with an isolated HOME
//! and no system Git config.

use std::{
    error::Error,
    path::{Path, PathBuf},
    process::Stdio,
};

use flow_contracts::{
    CHANGE_SET_MAX_DIFF_BYTES, CHANGE_SET_MAX_DIFF_LINES, CHANGE_SET_MAX_FILE_PATCH_BYTES,
    ContractError, DiffFileStatus,
};
use flow_git_cas::{
    GitDeliveryDriver, SharedRepoLocks,
    diff::{DiffFrom, DiffLimits, card_diff_within},
};
use tempfile::TempDir;
use tokio::process::Command;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

const CHILD: &str = "PROMETHEON_TEST_CHANGE_SETS_GIT_CHILD";
const T0: i64 = 1_700_000_000;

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
        .stdin(Stdio::null());
    let keys = [
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_AUTHOR_EMAIL",
        "GIT_COMMITTER_NAME",
        "GIT_COMMITTER_EMAIL",
    ];
    for key in keys {
        child.env_remove(key);
    }
    let out = child.output().await?;
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && text.contains("1 passed"), "{text}");
    Ok(false)
}

async fn git_env(repo: &Path, args: &[&str], env: &[(&str, &str)]) -> TestResult<String> {
    let out = (Command::new("git").arg("-C").arg(repo).args(args))
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .output()
        .await?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "git {args:?}: {stderr}");
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

async fn git(repo: &Path, args: &[&str]) -> TestResult<String> {
    git_env(repo, args, &[]).await
}

/// What no read may change.
#[derive(Debug, PartialEq)]
struct State {
    head: String,
    refs: String,
    tree: String,
    index: Vec<u8>,
}

struct Repo {
    _tmp: TempDir,
    path: PathBuf,
    marker: PathBuf,
    driver: GitDeliveryDriver,
    before: Option<State>,
}

impl Repo {
    async fn new() -> TestResult<Self> {
        let tmp = TempDir::new()?;
        let path = tmp.path().join("repo");
        tokio::fs::create_dir_all(&path).await?;
        git(&path, &["init", "-q", "-b", "main"]).await?;
        git(&path, &["config", "user.name", "Repo Owner"]).await?;
        git(&path, &["config", "user.email", "owner@example.invalid"]).await?;
        git(&path, &["config", "commit.gpgsign", "false"]).await?;
        let marker = tmp.path().join("network.marker");
        let driver = GitDeliveryDriver::new(SharedRepoLocks::default());
        Ok(Self {
            _tmp: tmp,
            path,
            marker,
            driver,
            before: None,
        })
    }

    /// Commits `files` (`None` deletes one) as `author` at `T0 + at` seconds.
    async fn commit(
        &self,
        files: &[(&str, Option<&str>)],
        message: &str,
        author: &str,
        at: i64,
    ) -> TestResult<String> {
        for (path, text) in files {
            match text {
                Some(text) => tokio::fs::write(self.path.join(path), text).await?,
                None => tokio::fs::remove_file(self.path.join(path)).await?,
            }
        }
        git(&self.path, &["add", "-A"]).await?;
        let date = format!("@{} +0000", T0 + at);
        let env = [
            ("GIT_AUTHOR_NAME", author),
            ("GIT_AUTHOR_DATE", &date),
            ("GIT_COMMITTER_DATE", &date),
        ];
        let message = format!("--message={message}");
        git_env(&self.path, &["commit", "-q", "--no-verify", &message], &env).await?;
        git(&self.path, &["rev-parse", "HEAD"]).await
    }

    /// Leaves work of the person's own in the checkout (staged, edited, untracked), makes the
    /// repository a partial clone of a remote whose every use leaves a marker, and notes the
    /// state that every read must leave as it is.
    async fn freeze(&mut self) -> TestResult {
        tokio::fs::write(self.path.join("staged.txt"), "staged\n").await?;
        git(&self.path, &["add", "--", "staged.txt"]).await?;
        tokio::fs::write(self.path.join("staged.txt"), "staged, then edited\n").await?;
        tokio::fs::write(self.path.join("untracked.txt"), "mine\n").await?;
        let url = format!("ext::sh -c touch% {}", self.marker.display());
        let config = [
            ("core.repositoryformatversion", "1"),
            ("extensions.partialClone", "origin"),
            ("remote.origin.url", url.as_str()),
            ("remote.origin.promisor", "true"),
            ("protocol.ext.allow", "always"),
        ];
        for (key, value) in config {
            git(&self.path, &["config", key, value]).await?;
        }
        self.before = Some(self.state().await?);
        Ok(())
    }

    async fn state(&self) -> TestResult<State> {
        let status = [
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "status",
            "--porcelain=v1",
            "-uall",
        ];
        Ok(State {
            head: git(&self.path, &["symbolic-ref", "HEAD"]).await?
                + &git(&self.path, &["rev-parse", "HEAD"]).await?,
            refs: git(
                &self.path,
                &["for-each-ref", "--format=%(refname) %(objectname)"],
            )
            .await?,
            tree: git(&self.path, &status).await?,
            index: tokio::fs::read(self.path.join(".git/index")).await?,
        })
    }

    async fn untouched(&self) -> TestResult {
        assert_eq!(
            Some(self.state().await?),
            self.before,
            "a read changed the repository"
        );
        assert!(!self.marker.exists(), "a read reached for the remote");
        Ok(())
    }
}

#[tokio::test]
async fn commits_between_lists_newest_first_cut_at_max_with_the_whole_count() -> TestResult {
    if !in_isolated_home("commits_between_lists_newest_first_cut_at_max_with_the_whole_count")
        .await?
    {
        return Ok(());
    }
    let mut repo = Repo::new().await?;
    let base = repo
        .commit(&[("a.txt", Some("a\n"))], "init", "Repo Owner", 0)
        .await?;
    let dash = repo
        .commit(&[("b.txt", Some("b\n"))], "--all -n 1", "Zoë Agent", 100)
        .await?;
    let broken = "first line\nsecond line\n\nbody";
    let two = repo
        .commit(&[("c.txt", Some("c\n"))], broken, "Ann Agent", 200)
        .await?;
    let head = repo
        .commit(&[("d.txt", Some("d\n"))], "third", "Ann Agent", 300)
        .await?;
    repo.freeze().await?;

    let (all, count) = repo
        .driver
        .commits_between(&repo.path, &base, &head, 50)
        .await?;
    repo.untouched().await?;
    let seen: Vec<_> = (all.iter())
        .map(|c| {
            (
                c.sha.as_str(),
                c.subject.as_str(),
                c.author.as_str(),
                c.committed_at_utc_ms,
            )
        })
        .collect();
    let ms = |at: i64| (T0 + at) * 1000;
    let expected = [
        (head.as_str(), "third", "Ann Agent", ms(300)),
        (two.as_str(), "first line second line", "Ann Agent", ms(200)),
        (dash.as_str(), "--all -n 1", "Zoë Agent", ms(100)),
    ];
    assert_eq!((seen.as_slice(), count), (&expected[..], 3));

    let (cut, count) = repo
        .driver
        .commits_between(&repo.path, &base, &head, 2)
        .await?;
    repo.untouched().await?;
    let cut: Vec<_> = cut.iter().map(|c| c.sha.as_str()).collect();
    assert_eq!((cut, count), (vec![head.as_str(), two.as_str()], 3));

    let (none, count) = repo
        .driver
        .commits_between(&repo.path, &head, &head, 50)
        .await?;
    repo.untouched().await?;
    assert!(none.is_empty() && count == 0);
    Ok(())
}

#[tokio::test]
async fn commit_reads_refuse_what_is_not_a_full_commit_id() -> TestResult {
    if !in_isolated_home("commit_reads_refuse_what_is_not_a_full_commit_id").await? {
        return Ok(());
    }
    let mut repo = Repo::new().await?;
    let base = repo
        .commit(&[("a.txt", Some("a\n"))], "init", "Repo Owner", 0)
        .await?;
    let head = repo
        .commit(&[("b.txt", Some("b\n"))], "work", "Ann Agent", 1)
        .await?;
    git(&repo.path, &["tag", "-a", "-m", "tag", "v1"]).await?;
    let tag = git(&repo.path, &["rev-parse", "v1"]).await?;
    let tree = git(&repo.path, &["rev-parse", "HEAD^{tree}"]).await?;
    repo.freeze().await?;

    // A missing id would be fetched from the promisor remote if a read let Git reach it.
    let missing = "1234567890".repeat(4);
    let (dashed, short, peeled) = (
        format!("-{}", &head[1..]),
        head[..12].to_owned(),
        format!("{head}^0"),
    );
    let refused = [
        "", "HEAD", "main", "--all", &short, &peeled, &dashed, &missing, &tree, &tag,
    ];
    for id in refused {
        let answers = [
            repo.driver
                .commits_between(&repo.path, id, &head, 5)
                .await
                .map(drop),
            repo.driver
                .commits_between(&repo.path, &base, id, 5)
                .await
                .map(drop),
            repo.driver
                .brought_commit(&repo.path, id, &base, &head)
                .await
                .map(drop),
            repo.driver
                .brought_commit(&repo.path, &head, id, &head)
                .await
                .map(drop),
            repo.driver
                .brought_commit(&repo.path, &head, &base, id)
                .await
                .map(drop),
        ];
        for (place, answer) in answers.iter().enumerate() {
            assert!(
                matches!(answer, Err(ContractError::InvalidInput(_))),
                "{id:?} at {place}: {answer:?}"
            );
        }
        repo.untouched().await?;
    }
    Ok(())
}

#[tokio::test]
async fn brought_commit_is_true_only_for_what_the_delivery_brought() -> TestResult {
    if !in_isolated_home("brought_commit_is_true_only_for_what_the_delivery_brought").await? {
        return Ok(());
    }
    let mut repo = Repo::new().await?;
    let old = repo
        .commit(&[("a.txt", Some("a\n"))], "init", "Repo Owner", 0)
        .await?;
    let previous = repo
        .commit(
            &[("main.txt", Some("m\n"))],
            "the person's own",
            "Repo Owner",
            1,
        )
        .await?;
    git(
        &repo.path,
        &["switch", "-q", "-c", "prometheon/session-0a1b2c3d", &old],
    )
    .await?;
    let brought = repo
        .commit(&[("s.txt", Some("s\n"))], "step work", "Ann Agent", 2)
        .await?;
    let later = repo
        .commit(&[("t.txt", Some("t\n"))], "later step work", "Ann Agent", 3)
        .await?;
    git(&repo.path, &["switch", "-q", "main"]).await?;
    git(
        &repo.path,
        &["merge", "-q", "--no-ff", "--no-edit", &brought],
    )
    .await?;
    let delivered = git(&repo.path, &["rev-parse", "HEAD"]).await?;
    repo.freeze().await?;

    let cases = [
        (
            "merged by the delivery",
            &brought,
            &previous,
            &delivered,
            true,
        ),
        ("fast-forwarded to", &brought, &old, &brought, true),
        ("already there", &old, &previous, &delivered, false),
        ("the head before", &previous, &previous, &delivered, false),
        ("not delivered", &later, &previous, &delivered, false),
    ];
    for (case, commit, before, after, expected) in cases {
        let answer = repo
            .driver
            .brought_commit(&repo.path, commit, before, after)
            .await?;
        assert_eq!(answer, expected, "{case}");
        repo.untouched().await?;
    }
    Ok(())
}

#[tokio::test]
async fn change_set_diff_names_every_kind_of_file_over_two_commits() -> TestResult {
    if !in_isolated_home("change_set_diff_names_every_kind_of_file_over_two_commits").await? {
        return Ok(());
    }
    let mut repo = Repo::new().await?;
    use std::fmt::Write as _;
    let story = (1..=12).fold(String::new(), |mut s, n| {
        let _ = writeln!(s, "line {n}");
        s
    });
    let moved = story.replace("line 6\n", "line six\n");
    let big = (1..=1_200).fold(String::new(), |mut s, n| {
        let _ = writeln!(s, "row {n}");
        s
    });
    let before = [
        ("changed.txt", Some("one\ntwo\n")),
        ("deleted.txt", Some("gone\n")),
        ("old-name.txt", Some(story.as_str())),
    ];
    let base = repo.commit(&before, "base", "Repo Owner", 0).await?;
    let first = [
        ("added.txt", Some("new\n")),
        ("changed.txt", Some("one\n2\n")),
        ("deleted.txt", None),
    ];
    repo.commit(&first, "first", "Ann Agent", 1).await?;
    let second = [
        ("old-name.txt", None),
        ("new-name.txt", Some(moved.as_str())),
        ("blob.bin", Some("\0\u{1}\u{2}bin")),
        ("big.txt", Some(big.as_str())),
    ];
    let head = repo.commit(&second, "second", "Ann Agent", 2).await?;
    repo.freeze().await?;

    let limits = DiffLimits {
        large_file_changed_lines: 1_000,
        large_patch_bytes: 256 * 1024,
        max_diff_lines: CHANGE_SET_MAX_DIFF_LINES,
        max_diff_bytes: CHANGE_SET_MAX_DIFF_BYTES,
        max_file_patch_bytes: CHANGE_SET_MAX_FILE_PATCH_BYTES,
    };
    let diff = card_diff_within(&repo.path, DiffFrom::Commit(&base), &head, limits, None).await?;
    repo.untouched().await?;
    assert_eq!(
        (diff.base_sha.as_str(), diff.head_sha.as_str()),
        (base.as_str(), head.as_str())
    );
    let mut seen: Vec<_> = (diff.files.iter())
        .map(|f| {
            (
                f.path.as_str(),
                f.old_path.as_deref(),
                f.status,
                f.insertions,
                f.deletions,
                f.is_binary,
                f.is_large_or_generated,
                f.hunks.is_some(),
            )
        })
        .collect();
    seen.sort_by_key(|file| file.0);
    use DiffFileStatus::{Added, Deleted, Modified, Renamed};
    let expected = [
        ("added.txt", None, Added, 1, 0, false, false, true),
        ("big.txt", None, Added, 1_200, 0, false, true, false),
        ("blob.bin", None, Added, 0, 0, true, false, false),
        ("changed.txt", None, Modified, 1, 1, false, false, true),
        ("deleted.txt", None, Deleted, 0, 1, false, false, true),
        (
            "new-name.txt",
            Some("old-name.txt"),
            Renamed,
            1,
            1,
            false,
            false,
            true,
        ),
    ];
    assert_eq!(seen, expected);
    Ok(())
}
