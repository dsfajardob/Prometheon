//! Pure rules of taking a delivery back (HC7, zero I/O): what blocks it, from plain facts the
//! delivery driver (Git) and the daemon (workspace store) gather, and which cards it marks.
//! A take-back never rewrites history: it is one revert commit on the target branch, and the
//! same revert on the session branch.

use flow_contracts::{BoardColumn, CardId, DeliveryRecord, SessionCard, TakeBackBlocked};

/// What is known about one delivery when it is to be taken back.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TakeBackFacts {
    /// The folder is a Git repository of its own (not a folder inside another repository).
    pub is_git_repo: bool,
    /// A commit on the session or target branch that already takes this delivery back.
    pub revert_found: Option<String>,
    /// The target branch exists and still contains the delivered head.
    pub delivered_on_target: bool,
    /// Why the target or the session branch cannot be written now: the session branch is gone
    /// or open in a worktree, either is a symbolic ref, or the target is being rebased or
    /// bisected.
    pub unwritable: Option<String>,
    /// Uncommitted files in the checkout that has the target open that the revert changes.
    pub files_in_the_way: Vec<String>,
    /// Files where the revert conflicts with later commits of the session or target branch,
    /// and files cards delivered later changed too ([`files_changed_later`]).
    pub conflicts: Vec<String>,
    /// The target branch no longer has any of the delivery's changes.
    pub nothing_to_revert: bool,
}

/// Why `record` cannot be taken back now, or `None` when it can. The first reason found wins:
/// not a Git folder, taken back already, nothing delivered, delivery gone from the target, a
/// branch that cannot be written, changes in the way, conflicts.
#[must_use]
pub fn take_back_blocked(
    record: &DeliveryRecord,
    facts: &TakeBackFacts,
) -> Option<TakeBackBlocked> {
    let refused = |reason: String| {
        Some(TakeBackBlocked::Refused {
            reason,
            files: Vec::new(),
        })
    };
    if !facts.is_git_repo {
        return refused(format!(
            "'{}' is not a Git repository of its own; nothing was changed",
            record.repo.display()
        ));
    }
    let revert = record
        .taken_back
        .as_ref()
        .map(|mark| mark.revert_commit.clone())
        .or_else(|| facts.revert_found.clone());
    if let Some(revert_commit) = revert {
        return Some(TakeBackBlocked::AlreadyTakenBack { revert_commit });
    }
    if record.previous_head == record.delivered_head {
        return refused("this delivery changed nothing, so there is nothing to take back".into());
    }
    if !facts.delivered_on_target {
        return refused(format!(
            "branch '{}' no longer contains this delivery; nothing was changed",
            record.target_branch
        ));
    }
    if let Some(reason) = &facts.unwritable {
        return refused(reason.clone());
    }
    if !facts.files_in_the_way.is_empty() {
        return Some(TakeBackBlocked::Refused {
            reason: format!(
                "uncommitted changes in the checkout of '{}' are in the way; commit, stash or \
                 move these files, then take it back again",
                record.target_branch
            ),
            files: sorted(&facts.files_in_the_way),
        });
    }
    if !facts.conflicts.is_empty() {
        return Some(TakeBackBlocked::Conflict {
            files: sorted(&facts.conflicts),
        });
    }
    if facts.nothing_to_revert {
        return refused("the target branch no longer has this delivery's changes".into());
    }
    None
}

/// The files of a delivery (`delivered`) that cards delivered after it changed too
/// (`later`, one list of paths per later delivery that was not taken back), sorted.
#[must_use]
pub fn files_changed_later(delivered: &[String], later: &[Vec<String>]) -> Vec<String> {
    let touched: Vec<String> = delivered
        .iter()
        .filter(|path| later.iter().any(|files| files.contains(path)))
        .cloned()
        .collect();
    sorted(&touched)
}

/// The cards a take-back of `record` marks: its cards that are in Done and not marked yet.
/// They stay in Done (`SessionCard::taken_back_delivery_id`); the user may requeue them.
#[must_use]
pub fn cards_to_mark(record: &DeliveryRecord, cards: &[SessionCard]) -> Vec<CardId> {
    let delivered = record.cards.as_deref().unwrap_or_default();
    cards
        .iter()
        .filter(|card| {
            delivered.contains(&card.id)
                && card.column == BoardColumn::Done
                && card.taken_back_delivery_id.is_none()
        })
        .map(|card| card.id.clone())
        .collect()
}

fn sorted(files: &[String]) -> Vec<String> {
    let mut files = files.to_vec();
    files.sort();
    files.dedup();
    files
}

#[cfg(test)]
mod tests {
    use flow_contracts::{DeliveryId, TakenBackMark};

    use super::*;

    fn record() -> DeliveryRecord {
        DeliveryRecord {
            delivery_id: DeliveryId::new("dlv_1"),
            repo: "/repo".into(),
            target_branch: "main".into(),
            previous_head: "p".into(),
            delivered_head: "d".into(),
            delivered_at_utc_ms: 1,
            session_id: None,
            folder_id: None,
            cards: Some(vec![CardId::new("c1"), CardId::new("c2")]),
            identity_source: None,
            taken_back: None,
        }
    }

    fn ok() -> TakeBackFacts {
        TakeBackFacts {
            is_git_repo: true,
            delivered_on_target: true,
            ..TakeBackFacts::default()
        }
    }

    #[test]
    fn blockers_in_order() {
        let refused =
            |r: Option<TakeBackBlocked>| matches!(r, Some(TakeBackBlocked::Refused { .. }));
        let rec = record();
        assert_eq!(take_back_blocked(&rec, &ok()), None);
        let marked = DeliveryRecord {
            taken_back: Some(TakenBackMark {
                revert_commit: "r1".into(),
                taken_back_at_utc_ms: 2,
            }),
            ..record()
        };
        let already = |c: &str| {
            Some(TakeBackBlocked::AlreadyTakenBack {
                revert_commit: c.into(),
            })
        };
        assert_eq!(take_back_blocked(&marked, &ok()), already("r1"));
        let found = TakeBackFacts {
            revert_found: Some("r2".into()),
            ..ok()
        };
        assert_eq!(take_back_blocked(&rec, &found), already("r2"));
        let not_git = TakeBackFacts {
            is_git_repo: false,
            ..found
        };
        assert!(refused(take_back_blocked(&rec, &not_git)));
        let empty = DeliveryRecord {
            delivered_head: "p".into(),
            ..record()
        };
        assert!(refused(take_back_blocked(&empty, &ok())));
        let gone = TakeBackFacts {
            delivered_on_target: false,
            ..ok()
        };
        assert!(refused(take_back_blocked(&rec, &gone)));
        let open = TakeBackFacts {
            unwritable: Some("open".into()),
            ..ok()
        };
        assert!(refused(take_back_blocked(&rec, &open)));
        let nothing = TakeBackFacts {
            nothing_to_revert: true,
            ..ok()
        };
        assert!(refused(take_back_blocked(&rec, &nothing)));
        let dirty = TakeBackFacts {
            files_in_the_way: vec!["b".into(), "a".into()],
            conflicts: vec!["c".into()],
            ..ok()
        };
        assert!(matches!(
            take_back_blocked(&rec, &dirty),
            Some(TakeBackBlocked::Refused { files, .. }) if files == ["a", "b"]
        ));
        let later = files_changed_later(&["x".into(), "y".into()], &[vec!["y".into(), "z".into()]]);
        let conflict = TakeBackFacts {
            conflicts: later,
            ..ok()
        };
        assert_eq!(
            take_back_blocked(&rec, &conflict),
            Some(TakeBackBlocked::Conflict {
                files: vec!["y".into()]
            })
        );
    }

    #[test]
    fn marks_only_its_done_cards_not_yet_marked() -> Result<(), serde_json::Error> {
        let card = |id: &str, column: &str, marked: Option<&str>| {
            serde_json::from_value::<SessionCard>(serde_json::json!({
                "id": id, "session_id": "ses_1", "code": id, "title": "t", "brief": "b",
                "column": column, "group_name": null, "tags": [], "depends_on_codes": [],
                "assigned_agent_name": null, "author_name": "a", "round": 1, "iteration": 1,
                "max_iterations": 1, "size": "M", "branch_name": null, "commits_count": 0,
                "passed_qa_first_try": true, "sent_back_count": 0, "total_tokens": 0,
                "updated_at_utc_ms": 0, "taken_back_delivery_id": marked,
            }))
        };
        let cards = [
            card("c1", "Done", None)?,
            card("c2", "Done", Some("dlv_0"))?,
            card("c3", "Done", None)?,
        ];
        assert_eq!(cards_to_mark(&record(), &cards), vec![CardId::new("c1")]);
        Ok(())
    }
}
