//! Each card's Git state, stored on the card when it changes (GETGIT-01): whether the branch
//! it records (`branch_name`, kept as its record: deliveries read it) is gone (`branch_gone`)
//! and how many of its commits the session's branches do not hold yet (`commits_count`). Git
//! is read by whoever writes the change, never by a GET: the session driver once it has
//! carried out the commands asked of it and whenever it settles (after card runs, merges,
//! deliveries, take-backs, requeues and tidy-ups), and a pass in the background once the
//! daemon serves (a branch changed while the daemon was off). Every write is a
//! compare-and-swap that leaves the session's status as stored, followed by `CardGitUpdated`.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use flow_contracts::{
    CardId, EventStore as _, NewEvent, Session, SessionEvent, SessionId, now_utc_ms,
    session_branch_name,
};
use flow_git_cas::GitDeliveryDriver;
use tokio::{task::JoinHandle, time::Instant};
use tokio_util::sync::CancellationToken;

use crate::{
    DaemonDb, WorkspaceDb,
    error::DaemonError,
    session_driver::{card_repos, own_card_branch},
    workspace_stores::{WorkspaceStore, WorkspaceStores},
};

/// Card commit counts already read, by (repository, card branch, card head, base heads): the
/// count depends only on them, and the branch is part of the key because a squashed card is
/// matched by its branch name. Owned by one writer; it starts over past [`COUNTS_KEPT`].
pub(crate) type CardCommitsCache = HashMap<(PathBuf, String, String, Vec<String>), u32>;

/// Past this many counts a [`CardCommitsCache`] starts over.
const COUNTS_KEPT: usize = 4096;

/// How many times a store write is tried again when the session changed meanwhile.
const WRITE_TRIES: usize = 8;

/// What Git says of each card that records a branch of its own: the card, the branch it
/// recorded, and its commits not yet in the session's branches summed over its Git folders
/// (`None` when the branch is gone from all of them).
#[derive(Debug, Default)]
pub(crate) struct CardGit(Vec<(CardId, String, Option<u32>)>);

/// Reads [`CardGit`] for `session` from its Git folders: one `for-each-ref` per folder, and a
/// count only for a head `cache` has not counted. `Ok(None)` when no card records a branch.
///
/// # Errors
/// When a folder cannot be read or Git fails: the stored values then stay as they are.
pub(crate) async fn read_card_git(
    store: &WorkspaceStore,
    delivery: &GitDeliveryDriver,
    session: &Session,
    cache: &mut CardCommitsCache,
) -> Result<Option<CardGit>, String> {
    let sid = &session.id;
    let prefix =
        flow_contracts::delivery::card_branch_prefix_of_session_branch(&session_branch_name(sid));
    let (Some(prefix), false) = (
        prefix,
        session.cards.iter().all(|c| c.branch_name.is_none()),
    ) else {
        return Ok(None);
    };
    let repos = card_repos(store, session)
        .await
        .map_err(|e| e.to_string())?;
    let mut found: HashMap<&CardId, u32> = HashMap::new();
    for r in &repos {
        let bases: Vec<&str> = r.bases.iter().map(String::as_str).collect();
        let heads =
            (delivery.branch_heads(&r.repo, &prefix, &bases).await).map_err(|e| e.to_string())?;
        let base_heads: Vec<String> = (bases.iter())
            .filter_map(|b| heads.get(*b).cloned())
            .collect();
        for card in &session.cards {
            let Some((branch, head)) =
                (own_card_branch(sid, card)).and_then(|b| heads.get(&b).cloned().map(|h| (b, h)))
            else {
                continue;
            };
            let key = (r.repo.clone(), branch, head, base_heads.clone());
            let commits = match cache.get(&key) {
                Some(commits) => *commits,
                None => {
                    let counted = delivery.commits_not_in(&r.repo, (&key.1, &key.2), &base_heads);
                    let commits = counted.await.map_err(|e| format!("{}: {e}", card.code))?;
                    if cache.len() >= COUNTS_KEPT {
                        cache.clear();
                    }
                    cache.insert(key, commits);
                    commits
                }
            };
            let sum = found.entry(&card.id).or_default();
            *sum = sum.saturating_add(commits);
        }
    }
    let cards = (session.cards.iter()).filter_map(|c| {
        let branch = c.branch_name.clone()?;
        Some((c.id.clone(), branch, found.get(&c.id).copied()))
    });
    Ok(Some(CardGit(cards.collect())))
}

/// Writes `read` onto the cards of `session` that still record the branch it was read for: a
/// gone branch is marked gone with no commits, its name kept. Returns the cards it changed.
pub(crate) fn apply_card_git(session: &mut Session, read: &CardGit) -> Vec<CardId> {
    let mut changed = Vec::new();
    for (card_id, branch, commits) in &read.0 {
        let recorded = |c: &&mut flow_contracts::SessionCard| {
            &c.id == card_id && c.branch_name.as_ref() == Some(branch)
        };
        let Some(card) = session.cards.iter_mut().find(recorded) else {
            continue;
        };
        let (gone, commits_count) = match commits {
            Some(commits) => (None, *commits),
            None => (Some(true), 0),
        };
        if card.branch_gone != gone || card.commits_count != commits_count {
            (card.branch_gone, card.commits_count) = (gone, commits_count);
            changed.push(card_id.clone());
        }
    }
    changed
}

/// The cards of `session` as a route answers them: one whose branch is gone shows no branch
/// and no commits. Pure: from the stored values alone.
pub(crate) fn present_card_git(mut session: Session) -> Session {
    for card in (session.cards.iter_mut()).filter(|c| c.branch_gone == Some(true)) {
        (card.branch_name, card.commits_count) = (None, 0);
    }
    session
}

/// Stores `read` on the session `sid` ([`store_card_git`]; with `read_at`, only while the
/// session is still the version Git was read against) and, when a value changed, logs
/// `CardGitUpdated` for those cards (committed before it is broadcast), so a screen showing
/// the session reads it again.
///
/// # Errors
/// When the store cannot be read or written.
pub(crate) async fn announce_card_git(
    db: &WorkspaceDb,
    sid: &SessionId,
    read: &CardGit,
    read_at: Option<i64>,
) -> Result<(), DaemonError> {
    let card_ids = store_card_git(db, sid, read, read_at).await?;
    if card_ids.is_empty() {
        return Ok(());
    }
    let event = SessionEvent::CardGitUpdated { card_ids };
    let new = NewEvent::session(sid.clone(), None, event);
    db.event_store().append(new).await?;
    Ok(())
}

/// [`apply_card_git`] on the stored session `sid`, written with a compare-and-swap on its
/// version: its status and everything else stay as stored. Returns the cards it changed.
/// With `read_at` (the session version Git was read against) it is written only while the
/// session is still that version, once: whoever wrote since holds the fresher state.
async fn store_card_git(
    db: &WorkspaceDb,
    sid: &SessionId,
    read: &CardGit,
    read_at: Option<i64>,
) -> Result<Vec<CardId>, DaemonError> {
    for _ in 0..WRITE_TRIES {
        let Some(mut session) = db.get_session(sid, None).await? else {
            return Ok(Vec::new());
        };
        let version = session.updated_at_utc_ms;
        if read_at.is_some_and(|at| at != version) {
            return Ok(Vec::new());
        }
        let changed = apply_card_git(&mut session, read);
        if changed.is_empty() {
            return Ok(changed);
        }
        session.updated_at_utc_ms = now_utc_ms();
        match db.update_session(&session, version).await {
            Err(DaemonError::Conflict { .. }) if read_at.is_some() => return Ok(Vec::new()),
            Err(DaemonError::Conflict { .. }) => {}
            written => return written.map(|_| changed),
        }
    }
    Err(DaemonError::Internal(format!(
        "Session '{sid}' kept changing during a write"
    )))
}

/// How long the start-up pass may read Git in one workspace, and in all of them.
const BOOT_WORKSPACE_LIMIT: Duration = Duration::from_secs(5);
const BOOT_PASS_LIMIT: Duration = Duration::from_secs(30);

/// The start-up pass, in the background once the daemon serves: in every known workspace the
/// cards whose stored Git state no longer matches Git (a branch moved or went while the daemon
/// was off) are stored again. Git is read through the read-only store, within
/// [`BOOT_WORKSPACE_LIMIT`] per workspace and [`BOOT_PASS_LIMIT`] in all; only a workspace
/// with a change is opened for writing, and one whose folder lock another process holds is
/// skipped. What it leaves is stored by each session driver when it next settles. `stop` ends
/// it (and the git it runs). The stop and the time limits cut only the reading and act between
/// sessions when storing: a session's write and its `CardGitUpdated` always finish together.
pub(crate) fn spawn_boot_refresh(
    daemon_db: DaemonDb,
    workspaces: Arc<WorkspaceStores>,
    delivery: GitDeliveryDriver,
    stop: CancellationToken,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let deadline = Instant::now() + BOOT_PASS_LIMIT;
        refresh_all(&daemon_db, &workspaces, &delivery, &stop, deadline).await;
    })
}

/// `true` once the pass must end: stopped, or out of time (logged).
fn pass_over(stop: &CancellationToken, deadline: Instant) -> bool {
    if stop.is_cancelled() {
        return true;
    }
    let over = Instant::now() >= deadline;
    if over {
        tracing::warn!("card branches not all read at start: time is up");
    }
    over
}

async fn refresh_all(
    daemon_db: &DaemonDb,
    workspaces: &WorkspaceStores,
    delivery: &GitDeliveryDriver,
    stop: &CancellationToken,
    deadline: Instant,
) {
    let known = tokio::select! {
        known = daemon_db.list_workspaces() => known,
        () = stop.cancelled() => return,
    };
    let Ok(known) = known else {
        return;
    };
    let mut cache = CardCommitsCache::new();
    for entry in known {
        if pass_over(stop, deadline) {
            return;
        }
        let root = &entry.root_path;
        // What was read before the time ran out is still stored.
        let mut changes = Vec::new();
        let limit = BOOT_WORKSPACE_LIMIT.min(deadline.saturating_duration_since(Instant::now()));
        let reading = read_workspace(workspaces, delivery, root, &mut cache, &mut changes);
        tokio::select! {
            read = tokio::time::timeout(limit, reading) => if read.is_err() {
                tracing::warn!(workspace = %root.display(), "card branches not all read at start: time is up");
            },
            () = stop.cancelled() => return,
        }
        if changes.is_empty() {
            continue;
        }
        // Past the pass's own deadline no store is opened for writing (folder lock, lease prune)
        // only to store nothing.
        if pass_over(stop, deadline) {
            return;
        }
        // Fails at once when another process holds the folder lock: skipped.
        let store = match workspaces.open(root).await {
            Ok(store) => store,
            Err(err) => {
                tracing::warn!(workspace = %root.display(), error = %err, "card branches not stored");
                continue;
            }
        };
        for (sid, read_at, read) in &changes {
            if pass_over(stop, deadline) {
                return;
            }
            // Never cut: the session's write and its announcement land together.
            if let Err(err) = announce_card_git(store.db(), sid, read, Some(*read_at)).await {
                tracing::warn!(session = %sid, error = %err, "card branches not stored");
            }
        }
        // Let go of the folder lock, unless a session driver holds the store already.
        let opened = store.paths().workspace_root.clone();
        drop(store);
        workspaces.release_unused(&opened).await;
    }
}

/// The sessions of the workspace at `root` whose stored card Git state Git no longer matches,
/// with the session version it was read against and what Git says, read through its
/// read-only store (left out of the cache and closed after), pushed onto `changes` one
/// session at a time.
async fn read_workspace(
    workspaces: &WorkspaceStores,
    delivery: &GitDeliveryDriver,
    root: &Path,
    cache: &mut CardCommitsCache,
    changes: &mut Vec<(SessionId, i64, CardGit)>,
) {
    let Some(store) = workspaces.read_uncached(root).await else {
        return;
    };
    read_sessions(&store, delivery, cache, changes).await;
    store.db().pool().close().await;
}

async fn read_sessions(
    store: &WorkspaceStore,
    delivery: &GitDeliveryDriver,
    cache: &mut CardCommitsCache,
    changes: &mut Vec<(SessionId, i64, CardGit)>,
) {
    let Ok(sessions) = store.db().list_sessions(None).await else {
        return;
    };
    // A session whose recorded branches are all gone already is not read again.
    let live = |s: &Session| {
        (s.cards.iter()).any(|c| c.branch_name.is_some() && c.branch_gone != Some(true))
    };
    for mut session in sessions.into_iter().filter(live) {
        let read_at = session.updated_at_utc_ms;
        match read_card_git(store, delivery, &session, cache).await {
            Ok(Some(read)) if !apply_card_git(&mut session, &read).is_empty() => {
                changes.push((session.id, read_at, read));
            }
            Ok(_) => {}
            Err(err) => tracing::debug!(session = %session.id, "card branches not read: {err}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn card(id: &str, branch: &str, commits: u32) -> serde_json::Value {
        json!({"id": id, "session_id": "ses", "code": id, "title": "C", "brief": "",
            "column": "Done", "group_name": null, "tags": [], "depends_on_codes": [],
            "assigned_agent_name": null, "author_name": "A", "round": 1, "iteration": 1,
            "max_iterations": 3, "size": "M", "branch_name": branch, "commits_count": commits,
            "passed_qa_first_try": false, "sent_back_count": 0, "total_tokens": 0, "updated_at_utc_ms": 1})
    }

    /// A reading lands only on a card that still records the branch it was read for (a card
    /// given a new branch meanwhile keeps it), marks a gone branch gone (its name kept as the
    /// card's record, shown as no branch), and changes nothing twice.
    #[test]
    fn only_cards_still_on_the_branch_read_are_written() -> Result<(), serde_json::Error> {
        let cards = [card("a", "x", 0), card("b", "y", 2), card("c", "new", 0)];
        let mut session: Session =
            serde_json::from_value(json!({"id": "ses", "project_name": "P",
            "title": "S", "brief": "", "status": "Completed", "yolo_enabled": false,
            "delivered_round": 0, "current_round": 1, "delivery_policy": "Manual",
            "commit_author_mode": "KeepAgentName", "turns": [], "cards": cards, "timeline": [],
            "assets": [], "created_at_utc_ms": 1, "updated_at_utc_ms": 1}))?;
        let read = CardGit(vec![
            (CardId::new("a"), "x".to_owned(), Some(3)),
            (CardId::new("b"), "y".to_owned(), None),
            (CardId::new("c"), "old".to_owned(), None),
        ]);
        let changed = apply_card_git(&mut session, &read);
        assert_eq!(changed, [CardId::new("a"), CardId::new("b")]);
        let got: Vec<_> = (session.cards.iter())
            .map(|c| (c.branch_name.as_deref(), c.branch_gone, c.commits_count))
            .collect();
        let want = [
            (Some("x"), None, 3),
            (Some("y"), Some(true), 0),
            (Some("new"), None, 0),
        ];
        assert_eq!(got, want);
        assert!(apply_card_git(&mut session, &read).is_empty());
        let shown = present_card_git(session.clone());
        let shown: Vec<_> = (shown.cards.iter())
            .map(|c| c.branch_name.as_deref())
            .collect();
        assert_eq!(shown, [Some("x"), None, Some("new")]);
        Ok(())
    }

    /// WORK-08: the start-up pass reads each known workspace's sessions without caching its
    /// store, and lets go of a store it opened to write a change (here a card branch that is
    /// gone): afterwards no store is open in the daemon and no folder lock is held.
    #[tokio::test]
    async fn the_start_up_pass_keeps_no_store_it_only_read()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let daemon_db = DaemonDb::connect(&tmp.path().join("data")).await?;
        let base = tokio::fs::canonicalize(tmp.path()).await?;
        // (workspace, its session's cards): only read, and changed.
        let cases = [("read", json!([])), ("changed", json!([card("a", "x", 0)]))];
        for (name, cards) in &cases {
            let ws = base.join(name);
            let db =
                WorkspaceDb::connect(&flow_contracts::WorkspacePaths::of(&ws).store_db).await?;
            let session: Session =
                serde_json::from_value(json!({"id": "ses", "project_name": "P",
                "title": "S", "brief": "", "status": "Completed", "yolo_enabled": false,
                "delivered_round": 0, "current_round": 1, "delivery_policy": "Manual",
                "commit_author_mode": "KeepAgentName", "turns": [], "cards": cards, "timeline": [],
                "assets": [], "created_at_utc_ms": 1, "updated_at_utc_ms": 1}))?;
            db.create_session(&session).await?;
            db.pool().close().await;
            daemon_db.ensure_workspace_registered(&ws).await?;
        }
        let workspaces = WorkspaceStores::new();
        let delivery = GitDeliveryDriver::new(flow_git_cas::SharedRepoLocks::default());
        let deadline = Instant::now() + BOOT_PASS_LIMIT;
        let stop = CancellationToken::new();
        refresh_all(&daemon_db, &workspaces, &delivery, &stop, deadline).await;
        assert!(workspaces.open_stores_snapshot().await.is_empty());
        let changed = flow_contracts::WorkspacePaths::of(&base.join("changed"));
        drop(crate::lock::acquire_dir_lock(&changed.root)?);
        let db = WorkspaceDb::connect(&changed.store_db).await?;
        let stored = db.get_session(&SessionId::new("ses"), None).await?;
        let gone = stored.and_then(|s| s.cards.first().and_then(|c| c.branch_gone));
        assert_eq!(gone, Some(true), "the change was stored");
        Ok(())
    }

    /// A count write leaves the session's status as stored, even where working it out again
    /// from its turns and cards would give another ("Needs you" for a Blocked card), and logs
    /// `CardGitUpdated` once; a write that changes nothing logs nothing.
    #[tokio::test]
    async fn a_count_write_keeps_the_status_and_is_announced_once()
    -> Result<(), Box<dyn std::error::Error>> {
        use flow_contracts::{EventFilter, EventPayload};
        let tmp = tempfile::TempDir::new()?;
        let db =
            WorkspaceDb::connect(&flow_contracts::WorkspacePaths::of(tmp.path()).store_db).await?;
        let cards = [card("a", "x", 0), card("b", "y", 0)];
        let mut session: Session =
            serde_json::from_value(json!({"id": "ses", "project_name": "P",
            "title": "S", "brief": "", "status": "Completed", "yolo_enabled": false,
            "delivered_round": 0, "current_round": 1, "delivery_policy": "Manual",
            "commit_author_mode": "KeepAgentName", "turns": [], "cards": cards, "timeline": [],
            "assets": [], "created_at_utc_ms": 1, "updated_at_utc_ms": 1}))?;
        if let Some(b) = session.cards.get_mut(1) {
            b.column = flow_contracts::BoardColumn::Blocked;
        }
        db.create_session(&session).await?;
        let sid = SessionId::new("ses");
        let read = CardGit(vec![(CardId::new("a"), "x".to_owned(), Some(2))]);
        for _ in 0..2 {
            announce_card_git(&db, &sid, &read, None).await?;
        }
        // A reading taken against an older version of the session is not stored: whoever
        // wrote since holds the fresher state.
        let stale = CardGit(vec![(CardId::new("a"), "x".to_owned(), Some(9))]);
        announce_card_git(&db, &sid, &stale, Some(1)).await?;
        let stored = db.get_session(&sid, None).await?.ok_or("no session")?;
        assert_eq!(stored.status, flow_contracts::SessionStatus::Completed);
        assert_eq!(stored.cards.first().map(|c| c.commits_count), Some(2));
        let filter = EventFilter {
            session_id: Some(sid),
            run_id: None,
        };
        let events = db.event_store().replay(&filter, 0, 100).await?;
        let announced: Vec<_> = (events.iter())
            .filter_map(|e| match &e.payload {
                EventPayload::Session(SessionEvent::CardGitUpdated { card_ids }) => {
                    Some(card_ids.clone())
                }
                EventPayload::Session(_) | EventPayload::Run(_) => None,
            })
            .collect();
        assert_eq!(announced, [vec![CardId::new("a")]]);
        Ok(())
    }
}
