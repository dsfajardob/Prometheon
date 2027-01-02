//! Recording a change set (CHANGES-04): what one run of a step without a card put on the session
//! branch in one folder, written once, right after the branch moved, by the session driver.
//!
//! Where the diff starts is the pure `review_base` (a repair or a send-back shows the step's
//! whole change of the round). The diff is made once, under [`CHANGE_SET_DIFF_SECONDS`], masked
//! and cut by the pure rules of `session_engine::change_sets`, and stored as a `CardDiffResponse`
//! at `WorkspacePaths::session_change_file`, so a GET later reads it without starting Git. Then the
//! row and its `ChangeSetRecorded` event are stored in one transaction, and the diff files past
//! the session's newest `kept` change sets are removed (their rows stay). A diff that cannot be
//! made keeps the row with `diff: unavailable` and one sentence; nothing here fails the step.
//! Once the row is stored, the step's comments of the round in that folder are re-anchored
//! against the new head and their positions stored (CHANGES-04E), so their GET reads no Git.

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    io::{Error, ErrorKind},
    path::{Path, PathBuf},
    time::Duration,
};

use flow_contracts::{
    CHANGE_SET_DIFF_SECONDS, CHANGE_SET_FILE_MAX_BYTES, CHANGE_SET_MAX_COMMITS,
    CHANGE_SET_MAX_DIFF_BYTES, CHANGE_SET_MAX_DIFF_LINES, CHANGE_SET_MAX_FILE_PATCH_BYTES,
    CHANGE_SET_MAX_FILES, CHANGE_SET_TEXT_MAX_CHARS, CardDiffFile, CardDiffResponse, CardId,
    ChangeSetCommit, ChangeSetDiffState, ChangeSetId, ChangeSetRecord, ContractError, DiffSummary,
    NodeId, ReviewComment, ReviewCommentAnchorStatus, ReviewCommentSide, RunId, SessionId, TurnId,
    WorkspacePaths, generate_prefixed_ulid, is_safe_relative_path, now_utc_ms,
};
use flow_engine::{
    mask_secrets, reanchor_comments,
    session_engine::change_sets::{
        change_summary, fit_change_files, mask_change_files, one_line, review_base,
    },
};
use flow_git_cas::{
    GitDeliveryDriver,
    diff::{DiffFrom, DiffLimits, card_diff_within, file_raw},
    git_raw_below,
};
use tokio::io::AsyncWriteExt;

use crate::{
    WorkspaceDb, error::DaemonError, sessions_db::CommentSubject,
    storage_compat::create_private_dirs,
};

/// The diff of a change set (and of a card, CHANGES-06): a file of more than 1,000 changed lines
/// or 256 KiB of patch is listed with its counts only.
pub(crate) const LIMITS: DiffLimits = DiffLimits {
    large_file_changed_lines: 1_000,
    large_patch_bytes: 256 * 1024,
    max_diff_lines: CHANGE_SET_MAX_DIFF_LINES,
    max_diff_bytes: CHANGE_SET_MAX_DIFF_BYTES,
    max_file_patch_bytes: CHANGE_SET_MAX_FILE_PATCH_BYTES,
};

/// One move of a unit's branch, as the session driver saw it.
pub(crate) struct StepChange<'a> {
    pub session_id: &'a SessionId,
    pub turn_id: &'a TurnId,
    /// The card the unit works: such a unit records nothing (its card holds its record).
    pub card_id: Option<&'a CardId>,
    pub round: u32,
    pub attempt: u32,
    pub run_scope: Option<String>,
    pub run_id: &'a RunId,
    pub folder_id: &'a str,
    pub repo: &'a Path,
    pub branch: &'a str,
    /// The branch before the run's work.
    pub base_sha: &'a str,
    /// The commit the run put on the branch; `None` when it moved nothing.
    pub head_sha: Option<&'a str>,
    pub node_ids: Vec<NodeId>,
    pub last_node_id: Option<NodeId>,
}

/// Records `change` as described in the module; `kept` is how many stored diffs the session
/// keeps. Answers the stored record, or `None` when nothing is recorded: a unit that works a
/// card, a run that moved nothing, or a commit a change set of this folder already ends at.
///
/// # Errors
/// The store failing; the stored diff file is then removed again.
pub(crate) async fn record_change_set(
    db: &WorkspaceDb,
    paths: &WorkspacePaths,
    git: &GitDeliveryDriver,
    change: StepChange<'_>,
    kept: usize,
) -> Result<Option<ChangeSetRecord>, DaemonError> {
    let moved = change.head_sha.filter(|h| *h != change.base_sha);
    let (Some(head), None) = (moved, change.card_id) else {
        return Ok(None);
    };
    let sid = change.session_id;
    let earlier = db.list_change_sets(sid).await?;
    if (earlier.iter()).any(|c| c.folder_id == change.folder_id && c.head_sha == head) {
        return Ok(None);
    }
    let from = review_base(
        &earlier,
        change.turn_id,
        change.round,
        change.folder_id,
        change.base_sha,
    );
    let mut record = ChangeSetRecord {
        id: ChangeSetId::new(generate_prefixed_ulid("chs")),
        session_id: sid.clone(),
        turn_id: change.turn_id.clone(),
        round: change.round,
        attempt: change.attempt,
        run_scope: change.run_scope,
        run_id: change.run_id.clone(),
        folder_id: change.folder_id.to_owned(),
        branch: change.branch.to_owned(),
        base_sha: change.base_sha.to_owned(),
        head_sha: head.to_owned(),
        review_base_sha: from,
        node_ids: change.node_ids,
        last_node_id: change.last_node_id,
        commits: Vec::new(),
        commit_count: 0,
        summary: DiffSummary::default(),
        files_left_out: None,
        diff: ChangeSetDiffState::Unavailable,
        diff_note: None,
        secrets_removed: None,
        recorded_at_utc_ms: now_utc_ms(),
    };
    let (repo, from) = (change.repo, record.review_base_sha.as_str());
    let read = async {
        let files = card_diff_within(repo, DiffFrom::Commit(from), head, LIMITS, None).await?;
        let commits = git.commits_between(repo, from, head, CHANGE_SET_MAX_COMMITS);
        Ok::<_, ContractError>((files.files, commits.await?))
    };
    let limit = Duration::from_secs(CHANGE_SET_DIFF_SECONDS);
    let mut written = None;
    let failed = match tokio::time::timeout(limit, read).await {
        Ok(Ok((files, (commits, count)))) => {
            let diff = keep_diff(&mut record, files, commits, count);
            match write_diff(paths, sid, &record.id, &diff).await {
                Ok(file) => written = Some(file),
                Err(err) => {
                    tracing::warn!(session = %sid, error = %err, "a change's diff not kept");
                }
            }
            written.is_none().then_some("could not be made")
        }
        Ok(Err(err)) => {
            tracing::warn!(session = %sid, error = %err, "a change's diff could not be made");
            Some("could not be made")
        }
        Err(_) => Some("took too long to make"),
    };
    if let Some(why) = failed {
        record.diff = ChangeSetDiffState::Unavailable;
        let branch = &record.branch;
        record.diff_note = Some(format!("The diff {why}. The work is on {branch}."));
    }
    let stored = db.insert_change_set(&record).await;
    if let Some(file) = written.filter(|_| !matches!(stored, Ok(true))) {
        let _ = tokio::fs::remove_file(file).await;
    }
    if !stored? {
        return Ok(None);
    }
    let step = CommentSubject::Step {
        turn_id: &record.turn_id,
        round: record.round,
    };
    let (folder, head) = (record.folder_id.as_str(), record.head_sha.as_str());
    let reanchored = reanchor_and_store(db, sid, step, folder, repo, head);
    match tokio::time::timeout(limit, reanchored).await {
        Ok(Ok(())) => {}
        Ok(Err(err)) => {
            tracing::warn!(session = %sid, error = %err, "step comments not re-anchored");
        }
        Err(_) => tracing::warn!(session = %sid, "re-anchoring step comments took too long"),
    }
    // The new change set is the newest: the oldest past `kept` are all earlier ones.
    let past = (earlier.len().saturating_add(1)).saturating_sub(kept);
    for old in earlier.iter().take(past) {
        if let Some(file) = paths.session_change_file(sid, &old.id) {
            let _ = tokio::fs::remove_file(file).await;
        }
    }
    Ok(Some(record))
}

/// Whether `path` is a blob at `commit`, from Git's tree only (no file bytes are read).
async fn blob_exists_at_commit(repo: &Path, commit: &str, path: &str) -> bool {
    if !is_safe_relative_path(path)
        || !matches!(commit.len(), 40 | 64)
        || !commit.bytes().all(|b| b.is_ascii_hexdigit())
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

/// Moves each New-side comment of `subject` (a step in a round, or a card) in `folder_id` to
/// where its quoted lines now stand at `head`, or marks it line changed, and stores those that
/// changed. A file Git cannot read (other than one gone, not a file or too large there) changes
/// nothing. A comment on a place in a medium has no lines: it stays anchored while its file is
/// still at `head` and is marked line changed once the file is gone (MEDIA-03).
pub(crate) async fn reanchor_and_store(
    db: &WorkspaceDb,
    session_id: &SessionId,
    subject: CommentSubject<'_>,
    folder_id: &str,
    repo: &Path,
    head: &str,
) -> Result<(), DaemonError> {
    let comments = db.list_review_comments(session_id, subject).await?;
    let ours: Vec<ReviewComment> = (comments.into_iter())
        .filter(|c| c.folder_id == folder_id && c.side == ReviewCommentSide::New)
        .collect();
    let (media, text): (Vec<&ReviewComment>, Vec<&ReviewComment>) =
        ours.iter().partition(|c| c.media_anchor.is_some());
    let mut present = BTreeMap::new();
    for path in media.iter().map(|c| c.path.as_str()) {
        if !present.contains_key(path) {
            present.insert(path, blob_exists_at_commit(repo, head, path).await);
        }
    }
    let paths: BTreeSet<&str> = text.iter().map(|c| c.path.as_str()).collect();
    let mut files = BTreeMap::new();
    for path in paths {
        match file_raw(repo, head, path).await {
            Ok(bytes) => {
                let text = String::from_utf8_lossy(&bytes);
                let lines = text.split_terminator('\n').map(str::to_owned).collect();
                files.insert(path.to_owned(), lines);
            }
            Err(ContractError::InvalidInput(_)) => {}
            Err(err) => return Err(err.into()),
        }
    }
    let now = (reanchor_comments(&ours, &files).into_iter()).map(|mut now| {
        if now.media_anchor.is_some() {
            now.anchor_status = match present.get(now.path.as_str()) {
                Some(true) => ReviewCommentAnchorStatus::Anchored,
                Some(false) | None => ReviewCommentAnchorStatus::LineChanged,
            };
        }
        now
    });
    let moved: Vec<ReviewComment> = (now.zip(&ours))
        .filter_map(|(now, was)| (now != *was).then_some(now))
        .collect();
    if moved.is_empty() {
        return Ok(());
    }
    db.store_review_comment_anchors(&moved).await
}

/// Fills `record` from the diff Git gave (masked, cut, summed up) and answers the diff to store.
fn keep_diff(
    record: &mut ChangeSetRecord,
    files: Vec<CardDiffFile>,
    commits: Vec<ChangeSetCommit>,
    count: u32,
) -> CardDiffResponse {
    let masked = mask_change_files(files, &mask_secrets);
    let mut marks = masked.secrets_removed;
    record.commits = (commits.into_iter())
        .map(|mut commit| {
            for text in [&mut commit.subject, &mut commit.author] {
                marks =
                    marks.saturating_add(u32::from(matches!(mask_secrets(text), Cow::Owned(_))));
                *text = one_line(text, CHANGE_SET_TEXT_MAX_CHARS, &mask_secrets);
            }
            commit
        })
        .collect();
    record.commit_count = count;
    record.summary = change_summary(&masked.files);
    record.secrets_removed = (marks > 0).then_some(marks);
    let mut diff = CardDiffResponse {
        base_sha: record.review_base_sha.clone(),
        head_sha: record.head_sha.clone(),
        since_last_review: false,
        from_saved_artifact: true,
        summary: record.summary.clone(),
        files: Vec::new(),
    };
    let frame =
        serde_json::to_vec(&diff).map_or(u64::MAX, |b| u64::try_from(b.len()).unwrap_or(u64::MAX));
    let room = CHANGE_SET_FILE_MAX_BYTES.saturating_sub(frame);
    let fitted = fit_change_files(masked.files, CHANGE_SET_MAX_FILES, room);
    let left = fitted.files_left_out;
    let bare = (fitted.files.iter()).filter(|f| f.hunks.is_none() && !f.is_binary);
    let mut note = Vec::new();
    if fitted.cut {
        note.push(match bare.count() {
            1 => " 1 file is listed without its lines.".to_owned(),
            n => format!(" {n} files are listed without their lines."),
        });
    }
    if left > 0 {
        note.push(format!(" {left} more files are not listed."));
        record.files_left_out = Some(left);
    }
    record.diff = if note.is_empty() {
        ChangeSetDiffState::Stored
    } else {
        ChangeSetDiffState::Cut
    };
    record.diff_note = (!note.is_empty())
        .then(|| format!("This change is too large to show whole:{}", note.concat()));
    diff.files = fitted.files;
    diff
}

/// Writes `diff` as the change set's file ([`write_change_file`]).
async fn write_diff(
    paths: &WorkspacePaths,
    sid: &SessionId,
    id: &ChangeSetId,
    diff: &CardDiffResponse,
) -> std::io::Result<PathBuf> {
    let bad = |why: &str| Error::new(ErrorKind::InvalidInput, why.to_owned());
    let file = paths
        .session_change_file(sid, id)
        .ok_or_else(|| bad("no file"))?;
    let bytes = serde_json::to_vec(diff)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > CHANGE_SET_FILE_MAX_BYTES {
        return Err(bad("the diff is too large"));
    }
    write_change_file(paths, sid, &file, &bytes).await?;
    Ok(file)
}

/// Writes `bytes` as `file` of the session's `changes` folder: under a temporary name, then
/// renamed, and never through a link anywhere from `.prometheon` down to that folder.
pub(crate) async fn write_change_file(
    paths: &WorkspacePaths,
    sid: &SessionId,
    file: &Path,
    bytes: &[u8],
) -> std::io::Result<()> {
    let bad = |why: &str| Error::new(ErrorKind::InvalidInput, why.to_owned());
    let dir = paths
        .session_changes_dir(sid)
        .ok_or_else(|| bad("no folder"))?;
    if file.parent() != Some(dir.as_path()) {
        return Err(bad("not in the folder"));
    }
    // `.prometheon` itself and every folder below it on the way.
    let below: Vec<&Path> = (dir.ancestors())
        .take_while(|at| at.starts_with(&paths.root))
        .collect();
    for at in &below {
        no_link(at).await?;
    }
    create_private_dirs(&dir)?;
    for at in &below {
        no_link(at).await?;
    }
    let tmp = dir.join(format!(".{}.tmp", uuid::Uuid::new_v4().simple()));
    let mut open = tokio::fs::OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    open.mode(0o600);
    let written = async {
        let mut out = open.open(&tmp).await?;
        out.write_all(bytes).await?;
        out.sync_all().await?;
        tokio::fs::rename(&tmp, file).await
    };
    if let Err(err) = written.await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(err);
    }
    Ok(())
}

/// Refuses a link at `at`; a missing `at` is fine.
async fn no_link(at: &Path) -> std::io::Result<()> {
    match tokio::fs::symlink_metadata(at).await {
        Ok(meta) if meta.file_type().is_symlink() => {
            Err(Error::new(ErrorKind::InvalidInput, "a link"))
        }
        Ok(_) => Ok(()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use flow_contracts::{CardId, EventStore as _, NodeId, RunId, SessionId, TurnId};
    use flow_git_cas::{GitDeliveryDriver, SharedRepoLocks};

    use super::{StepChange, WorkspaceDb, WorkspacePaths, record_change_set};

    type Res<T = ()> = Result<T, Box<dyn std::error::Error>>;

    fn git(dir: &Path, args: &[&str]) -> Res<String> {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=T", "-c", "user.email=t@x.invalid"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(std::process::Stdio::null())
            .output()?;
        if !out.status.success() {
            return Err(format!("git {args:?}: {out:?}").into());
        }
        Ok(String::from_utf8(out.stdout)?.trim().to_owned())
    }

    /// A commit on top of the checkout of `repo` that writes `files` (name, text).
    fn commit(repo: &Path, files: &[(String, String)]) -> Res<String> {
        for (name, text) in files {
            std::fs::write(repo.join(name), text)?;
        }
        git(repo, &["add", "-A"])?;
        git(repo, &["commit", "-q", "--allow-empty", "-m", "work"])?;
        git(repo, &["rev-parse", "HEAD"])
    }

    struct Fixture {
        _tmp: tempfile::TempDir,
        repo: std::path::PathBuf,
        paths: WorkspacePaths,
        db: WorkspaceDb,
        git: GitDeliveryDriver,
        sid: SessionId,
        turn: TurnId,
        run: RunId,
    }

    async fn fixture() -> Res<Fixture> {
        let tmp = tempfile::TempDir::new()?;
        let repo = std::fs::canonicalize(tmp.path())?.join("repo");
        std::fs::create_dir_all(&repo)?;
        git(&repo, &["init", "-q", "-b", "main"])?;
        let paths = WorkspacePaths::of(&repo);
        let db = WorkspaceDb::connect(&paths.store_db).await?;
        let git = GitDeliveryDriver::new(SharedRepoLocks::default());
        let (sid, turn, run) = (
            SessionId::new("ses_1"),
            TurnId::new("build"),
            RunId::new("r"),
        );
        Ok(Fixture {
            _tmp: tmp,
            repo,
            paths,
            db,
            git,
            sid,
            turn,
            run,
        })
    }

    impl Fixture {
        fn change<'a>(&'a self, base: &'a str, head: Option<&'a str>) -> StepChange<'a> {
            StepChange {
                session_id: &self.sid,
                turn_id: &self.turn,
                card_id: None,
                round: 1,
                attempt: 1,
                run_scope: None,
                run_id: &self.run,
                folder_id: "fld_1",
                repo: &self.repo,
                branch: "prometheon/session-0a1b2c3d",
                base_sha: base,
                head_sha: head,
                node_ids: vec![NodeId::new("n_work")],
                last_node_id: None,
            }
        }

        async fn record(&self, change: StepChange<'_>, kept: usize) -> Res<bool> {
            let made = record_change_set(&self.db, &self.paths, &self.git, change, kept).await?;
            Ok(made.is_some())
        }

        fn kept_file(&self, id: &flow_contracts::ChangeSetId) -> bool {
            (self.paths.session_change_file(&self.sid, id)).is_some_and(|f| f.is_file())
        }
    }

    /// Acceptance 2, 4 and 8: the row and its event are committed when the event is broadcast;
    /// a card's unit, a run that moved nothing and the same run again add no row; with a limit
    /// of 2 the newest two diff files and every row stay.
    #[tokio::test]
    async fn rows_are_stored_once_announced_after_commit_and_old_diffs_pruned() -> Res {
        let f = fixture().await?;
        let c0 = commit(&f.repo, &[])?;
        let mut heads = Vec::new();
        for n in 1..=3 {
            heads.push(commit(&f.repo, &[(format!("f{n}.txt"), format!("{n}\n"))])?);
        }
        let mut events = f.db.event_store().subscribe();
        let pool = f.db.pool().clone();
        let watcher = tokio::spawn(async move {
            let event = events.recv().await?;
            let sql = "SELECT (SELECT COUNT(*) FROM events WHERE seq = ?1) \
                       + (SELECT COUNT(*) FROM change_sets)";
            let seq = i64::try_from(event.seq)?;
            let n: i64 = sqlx::query_scalar(sql).bind(seq).fetch_one(&pool).await?;
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>((event, n))
        });
        assert!(f.record(f.change(&c0, Some(&heads[0])), 2).await?);
        let (event, committed) = watcher.await?.map_err(|e| e.to_string())?;
        assert_eq!(
            committed, 2,
            "the row and the event were stored before the broadcast"
        );
        let kind = crate::event_store::event_kind_label(&event.payload);
        assert_eq!(kind, "session.change_set_recorded");
        let card = CardId::new("crd_1");
        let refused = [
            f.change(&c0, Some(&heads[0])),
            f.change(&heads[0], None),
            f.change(&heads[0], Some(&heads[0])),
            StepChange {
                card_id: Some(&card),
                ..f.change(&heads[0], Some(&heads[1]))
            },
        ];
        for change in refused {
            assert!(!f.record(change, 2).await?);
        }
        assert!(f.record(f.change(&heads[0], Some(&heads[1])), 2).await?);
        assert!(f.record(f.change(&heads[1], Some(&heads[2])), 2).await?);
        let rows = f.db.list_change_sets(&f.sid).await?;
        let kept: Vec<bool> = rows.iter().map(|r| f.kept_file(&r.id)).collect();
        assert_eq!(kept, [false, true, true]);
        // One chain of the step's own changes: the last diff starts where the first did.
        let bases: Vec<&str> = rows.iter().map(|r| r.review_base_sha.as_str()).collect();
        assert_eq!(bases, [c0.as_str(); 3]);
        Ok(())
    }

    /// Acceptance 6 and 7: 400 files list 300 and say 100 more, a file of 6,000 changed lines
    /// is listed without its lines, the file stays under 2 MiB; a diff Git cannot make keeps the
    /// row as unavailable in one sentence with no path and none of Git's text.
    #[tokio::test]
    async fn large_changes_are_cut_and_a_diff_that_cannot_be_made_is_unavailable() -> Res {
        let f = fixture().await?;
        let c0 = commit(&f.repo, &[])?;
        let big = (0..6_000).fold(String::new(), |mut s, n| {
            use std::fmt::Write as _;
            let _ = writeln!(s, "line {n}");
            s
        });
        let mut files = vec![("a_big.txt".to_owned(), big)];
        files.extend((0..399).map(|n| (format!("f{n:03}.txt"), format!("{n}\n"))));
        let c1 = commit(&f.repo, &files)?;
        assert!(f.record(f.change(&c0, Some(&c1)), 200).await?);
        let rows = f.db.list_change_sets(&f.sid).await?;
        let row = rows.first().ok_or("one row")?;
        let listed = (row.summary.files.len(), row.files_left_out, row.diff);
        assert_eq!(
            listed,
            (300, Some(100), flow_contracts::ChangeSetDiffState::Cut)
        );
        let note = row.diff_note.as_deref().unwrap_or_default();
        assert!(note.ends_with(" 100 more files are not listed."), "{note}");
        let file = f.paths.session_change_file(&f.sid, &row.id).ok_or("path")?;
        assert!(std::fs::metadata(&file)?.len() <= flow_contracts::CHANGE_SET_FILE_MAX_BYTES);
        let diff: flow_contracts::CardDiffResponse =
            serde_json::from_slice(&std::fs::read(&file)?)?;
        let first = diff.files.first().ok_or("files")?;
        let shown = (diff.files.len(), first.path.as_str(), first.insertions);
        assert_eq!(shown, (300, "a_big.txt", 6_000));
        assert!(first.hunks.is_none());

        // A start commit Git no longer has.
        let (missing, c2) = ("f".repeat(40), commit(&f.repo, &[])?);
        assert!(f.record(f.change(&missing, Some(&c2)), 200).await?);
        let rows = f.db.list_change_sets(&f.sid).await?;
        let row = rows.last().ok_or("two rows")?;
        assert_eq!(row.diff, flow_contracts::ChangeSetDiffState::Unavailable);
        let note = row.diff_note.as_deref().unwrap_or_default();
        assert_eq!(
            note,
            "The diff could not be made. The work is on prometheon/session-0a1b2c3d."
        );
        assert!(!f.kept_file(&row.id));
        Ok(())
    }

    #[tokio::test]
    async fn duplicate_media_comments_on_same_path_reanchor_consistently() -> Res {
        use flow_contracts::{
            MediaCommentAnchor, ReviewComment, ReviewCommentAnchorStatus, ReviewCommentId,
            ReviewCommentSide, ReviewCommentState,
        };

        let f = fixture().await?;
        std::fs::create_dir_all(f.repo.join("assets"))?;
        let c1 = commit(
            &f.repo,
            &[("assets/hero.png".to_owned(), "png-bytes".to_owned())],
        )?;
        let card_id = CardId::new("crd_media");
        for idx in 0..2_i64 {
            let comment = ReviewComment {
                id: ReviewCommentId::generate(),
                session_id: f.sid.clone(),
                card_id: Some(card_id.clone()),
                turn_id: None,
                round: None,
                folder_id: "fld_1".to_owned(),
                commit_sha: c1.clone(),
                path: "assets/hero.png".to_owned(),
                side: ReviewCommentSide::New,
                start_line: 0,
                end_line: 0,
                line_text: String::new(),
                body: format!("Media note {idx}"),
                state: ReviewCommentState::Open,
                developer_answer: None,
                anchor_status: ReviewCommentAnchorStatus::LineChanged,
                created_at_ms: 100 + idx,
                updated_at_ms: 100 + idx,
                asset_id: None,
                media_anchor: Some(MediaCommentAnchor::ImagePoint {
                    x_norm: 0.25,
                    y_norm: 0.5,
                }),
            };
            f.db.insert_review_comment(&comment).await?;
        }

        super::reanchor_and_store(
            &f.db,
            &f.sid,
            crate::sessions_db::CommentSubject::Card(&card_id),
            "fld_1",
            &f.repo,
            &c1,
        )
        .await?;
        let anchored = f.db.list_review_comments(&f.sid, &card_id).await?;
        assert_eq!(anchored.len(), 2);
        assert!(
            anchored
                .iter()
                .all(|c| c.anchor_status == ReviewCommentAnchorStatus::Anchored)
        );

        std::fs::remove_file(f.repo.join("assets/hero.png"))?;
        git(&f.repo, &["add", "-A"])?;
        git(&f.repo, &["commit", "-q", "-m", "remove asset"])?;
        let c2 = git(&f.repo, &["rev-parse", "HEAD"])?;

        super::reanchor_and_store(
            &f.db,
            &f.sid,
            crate::sessions_db::CommentSubject::Card(&card_id),
            "fld_1",
            &f.repo,
            &c2,
        )
        .await?;
        let detached = f.db.list_review_comments(&f.sid, &card_id).await?;
        assert!(
            detached
                .iter()
                .all(|c| c.anchor_status == ReviewCommentAnchorStatus::LineChanged)
        );
        Ok(())
    }
}
