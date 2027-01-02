//! Pure rules of a session's first usable version and of deleting an unfinished card (HC7,
//! zero I/O, no clock reads): when `Session::first_version_at_utc_ms` is recorded
//! ([`record_first_version`]) and when deleting a card would lose its commits
//! ([`guard_card_delete`]). The daemon reads the facts, writes the result and emits
//! `SessionEvent::FirstVersionDelivered`.

/// What one delivery to a target branch tells the first-version rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FirstVersionFacts {
    /// The session's `first_version_at_utc_ms` as stored now.
    pub recorded_at_utc_ms: Option<i64>,
    /// The session is a top-level session (not a child of another session).
    pub top_level: bool,
    /// How many `Done` cards this delivery brought into the target branch.
    pub done_cards_delivered: u32,
    /// When the delivery reached the target branch.
    pub delivered_at_utc_ms: i64,
}

/// The time to record as the session's first version now, or `None` when nothing changes:
/// the session is not top-level, the delivery carried no `Done` card, or a first version is
/// already recorded (it is never overwritten).
#[must_use]
pub fn record_first_version(facts: FirstVersionFacts) -> Option<i64> {
    if facts.recorded_at_utc_ms.is_some() || !facts.top_level || facts.done_cards_delivered == 0 {
        return None;
    }
    Some(facts.delivered_at_utc_ms)
}

/// Why a card may not be deleted as asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CardDeleteRefusal {
    /// The card's branch holds commits that deleting it would lose; the user must confirm.
    #[error("deleting this card loses its {commits_count} commit(s); confirm to delete")]
    CommitsWouldBeLost { commits_count: u32 },
}

/// Allows deleting a card unless its branch holds commits and the caller did not pass the
/// user's explicit confirmation that they may be lost. Never decides to delete on its own.
pub fn guard_card_delete(
    commits_count: u32,
    commit_loss_confirmed: bool,
) -> Result<(), CardDeleteRefusal> {
    if commits_count > 0 && !commit_loss_confirmed {
        return Err(CardDeleteRefusal::CommitsWouldBeLost { commits_count });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(recorded: Option<i64>, top_level: bool, done: u32) -> FirstVersionFacts {
        FirstVersionFacts {
            recorded_at_utc_ms: recorded,
            top_level,
            done_cards_delivered: done,
            delivered_at_utc_ms: 900,
        }
    }

    #[test]
    fn first_version_is_recorded_once_for_top_level_done_deliveries() {
        let cases = [
            ("first done delivery", facts(None, true, 1), Some(900)),
            (
                "already recorded is never overwritten",
                facts(Some(100), true, 2),
                None,
            ),
            (
                "non-top-level session is skipped",
                facts(None, false, 1),
                None,
            ),
            ("delivery without a done card", facts(None, true, 0), None),
        ];
        for (name, input, expected) in cases {
            assert_eq!(record_first_version(input), expected, "{name}");
        }
    }

    #[test]
    fn card_delete_needs_confirmation_when_commits_would_be_lost() {
        let cases = [
            (0, false, Ok(())),
            (0, true, Ok(())),
            (3, true, Ok(())),
            (
                3,
                false,
                Err(CardDeleteRefusal::CommitsWouldBeLost { commits_count: 3 }),
            ),
        ];
        for (commits, confirmed, expected) in cases {
            assert_eq!(
                guard_card_delete(commits, confirmed),
                expected,
                "{commits} {confirmed}"
            );
        }
    }
}
