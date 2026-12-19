//! Each card's Git state, stored on the card when it changes (GETGIT-01): whether the branch
//! it records (`branch_name`, kept as its record: deliveries read it) is gone (`branch_gone`)
//! and how many of its commits the session's branches do not hold yet (`commits_count`). Git is read by whoever writes the change, never by a GET: the
//! session driver once it has carried out a command and whenever it settles (after card runs,
//! merges, deliveries, take-backs, requeues and tidy-ups), and the daemon's start for every
//! workspace (a branch changed while the daemon was off).

use std::{collections::HashMap, path::PathBuf};

use flow_contracts::{CardId, Session, now_utc_ms, session_branch_name};
use flow_git_cas::GitDeliveryDriver;

use crate::{
    DaemonDb, WorkspaceDb, WorkspaceLookup,
    error::DaemonError,
    lock::acquire_dir_lock,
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
/// gone branch is marked gone with no commits, its name kept. `true` when a value changed.
pub(crate) fn apply_card_git(session: &mut Session, read: &CardGit) -> bool {
    let mut changed = false;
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
            changed = true;
        }
    }
    changed
}

/// The cards of `session` as a session GET answers them: one whose branch is gone shows no
/// branch and no commits. Pure: from the stored values alone.
pub(crate) fn present_card_git(mut session: Session) -> Session {
    for card in (session.cards.iter_mut()).filter(|c| c.branch_gone == Some(true)) {
        (card.branch_name, card.commits_count) = (None, 0);
    }
    session
}

/// The daemon's start, before it serves a request: in every known workspace the cards whose
/// stored Git state no longer matches Git (a branch moved or went while the daemon was off)
/// are written again. Read through the read-only store; only a workspace with a change is
/// opened for writing, under its folder lock, and closed again.
pub async fn refresh_card_git_at_boot(
    daemon_db: &DaemonDb,
    workspaces: &WorkspaceStores,
    delivery: &GitDeliveryDriver,
) {
    let Ok(known) = daemon_db.list_workspaces().await else {
        return;
    };
    let mut cache = CardCommitsCache::new();
    for entry in known {
        let Ok(WorkspaceLookup::Open(store)) = workspaces.lookup(&entry.root_path).await else {
            continue;
        };
        let Ok(sessions) = store.db().list_sessions(None).await else {
            continue;
        };
        let mut changes = Vec::new();
        // A session whose recorded branches are all gone already is not read again.
        let live = |s: &Session| {
            (s.cards.iter()).any(|c| c.branch_name.is_some() && c.branch_gone != Some(true))
        };
        for mut session in sessions.into_iter().filter(live) {
            match read_card_git(&store, delivery, &session, &mut cache).await {
                Ok(Some(read)) if apply_card_git(&mut session, &read) => {
                    changes.push((session.id, read));
                }
                Ok(_) => {}
                Err(err) => {
                    tracing::debug!(session = %session.id, "card branches not read: {err}");
                }
            }
        }
        if changes.is_empty() {
            continue;
        }
        let paths = store.paths().clone();
        drop(store);
        workspaces.evict(&paths.workspace_root).await;
        let lock_dir = paths.root.clone();
        let written = async {
            let lock = tokio::task::spawn_blocking(move || acquire_dir_lock(&lock_dir))
                .await
                .map_err(|e| DaemonError::Internal(format!("workspace lock task failed: {e}")))??;
            let done = match WorkspaceDb::connect(&paths.store_db).await {
                Ok(db) => {
                    let mut done = Ok(());
                    for (sid, read) in &changes {
                        done = done.and(store_card_git(&db, sid, read).await);
                    }
                    db.pool().close().await;
                    done
                }
                Err(err) => Err(err),
            };
            lock.release();
            done
        };
        if let Err(err) = written.await {
            let root = paths.workspace_root.display();
            tracing::warn!(workspace = %root, error = %err, "card branches not stored");
        }
    }
}

/// [`apply_card_git`] on the stored session `sid`, written with a compare-and-swap on its
/// version (its status and everything else as stored).
async fn store_card_git(
    db: &WorkspaceDb,
    sid: &flow_contracts::SessionId,
    read: &CardGit,
) -> Result<(), DaemonError> {
    for _ in 0..WRITE_TRIES {
        let Some(mut session) = db.get_session(sid, None).await? else {
            return Ok(());
        };
        let version = session.updated_at_utc_ms;
        if !apply_card_git(&mut session, read) {
            return Ok(());
        }
        session.updated_at_utc_ms = now_utc_ms();
        match db.update_session(&session, version).await {
            Err(DaemonError::Conflict { .. }) => {}
            written => return written.map(drop),
        }
    }
    Err(DaemonError::Internal(format!(
        "Session '{sid}' kept changing during a write"
    )))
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
        assert!(apply_card_git(&mut session, &read));
        let got: Vec<_> = (session.cards.iter())
            .map(|c| (c.branch_name.as_deref(), c.branch_gone, c.commits_count))
            .collect();
        let want = [
            (Some("x"), None, 3),
            (Some("y"), Some(true), 0),
            (Some("new"), None, 0),
        ];
        assert_eq!(got, want);
        assert!(!apply_card_git(&mut session, &read));
        let shown = present_card_git(session);
        let shown: Vec<_> = (shown.cards.iter())
            .map(|c| c.branch_name.as_deref())
            .collect();
        assert_eq!(shown, [Some("x"), None, Some("new")]);
        Ok(())
    }
}
