//! Pure rules of a board card (HC7, zero I/O, no clock): which column change is legal for which
//! reason and who makes it, and whether a card may be edited or deleted. The session driver
//! asks [`check_move`] with the column the store holds before it writes a move.

use std::fmt;

use flow_contracts::{BoardColumn, CardMoveReason};

use super::state::EngineCard;

/// Who moves a card: the run itself (the session's driver), or a person.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mover {
    Run,
    Person,
}

/// Why a move is refused. `Display` is one plain sentence a route can show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveRefused {
    /// The card is already in the column the move would put it in.
    AlreadyThere(BoardColumn),
    /// The move is not allowed from the column the card is in.
    WrongColumn {
        reason: CardMoveReason,
        from: BoardColumn,
    },
    /// The move is not this mover's to make.
    NotYours { reason: CardMoveReason, by: Mover },
}

impl fmt::Display for MoveRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyThere(column) => write!(f, "The card is already in {}.", label(*column)),
            Self::WrongColumn { reason, from } => {
                write!(
                    f,
                    "A card in {} cannot be {}.",
                    label(*from),
                    doing(*reason)
                )
            }
            Self::NotYours {
                by: Mover::Person, ..
            } => f.write_str("Only the run moves a card there; you can return it to the Backlog."),
            Self::NotYours { by: Mover::Run, .. } => {
                f.write_str("Only a person returns a card to the Backlog.")
            }
        }
    }
}

/// Where a move for `reason` puts a card in `from`, made by `by`, or why it is refused.
/// A Done card moves only when a taken-back card is put back (the caller has checked its
/// taken-back mark); a person moves a card only back to the Backlog.
pub fn check_move(
    reason: CardMoveReason,
    by: Mover,
    from: BoardColumn,
) -> Result<BoardColumn, MoveRefused> {
    use BoardColumn::{Backlog, Blocked, Done, HumanReview, InProgress, ToTest};
    let not_done_or_blocked = !matches!(from, Done | Blocked);
    let in_loop = matches!(from, InProgress | ToTest);
    // For each reason: the columns it moves a card from, the column it moves it to, and who.
    let (allowed_from, to, mover) = match reason {
        CardMoveReason::Finished => (from != Done, Done, Mover::Run),
        CardMoveReason::Requeued => (from == Done, Backlog, Mover::Person),
        CardMoveReason::SentBackToFix => (
            matches!(from, Blocked | HumanReview),
            InProgress,
            Mover::Run,
        ),
        CardMoveReason::MergeBlocked => (not_done_or_blocked, Blocked, Mover::Run),
        CardMoveReason::Returned => (!matches!(from, Done | Backlog), Backlog, Mover::Person),
        CardMoveReason::Started => (matches!(from, Backlog | Blocked), InProgress, Mover::Run),
        CardMoveReason::Checking => (from == InProgress, ToTest, Mover::Run),
        CardMoveReason::FindingsReturned => (from == ToTest, InProgress, Mover::Run),
        CardMoveReason::PassedChecks => (in_loop, HumanReview, Mover::Run),
        CardMoveReason::ChecksNotPassed => (in_loop, HumanReview, Mover::Run),
        CardMoveReason::NextRound => (in_loop, Backlog, Mover::Run),
        CardMoveReason::Failed => (not_done_or_blocked, Blocked, Mover::Run),
        CardMoveReason::SentBack => (from == HumanReview, InProgress, Mover::Run),
        CardMoveReason::PrerequisiteBlocked => (not_done_or_blocked, Blocked, Mover::Run),
    };
    if by != mover {
        return Err(MoveRefused::NotYours { reason, by });
    }
    if from == to {
        return Err(MoveRefused::AlreadyThere(to));
    }
    if !allowed_from {
        return Err(MoveRefused::WrongColumn { reason, from });
    }
    Ok(to)
}

/// Why a card may not be edited or deleted. `Display` is one plain sentence a route can show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CardLocked {
    /// Only a Backlog card is edited or deleted.
    NotInBacklog(BoardColumn),
    /// The card is in the round's selection: the run works on it.
    Selected,
    /// Other cards depend on it (their codes).
    DependedOn(Vec<String>),
}

impl fmt::Display for CardLocked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotInBacklog(column) => write!(
                f,
                "The card is in {}; return it to the Backlog to change it.",
                label(*column)
            ),
            Self::Selected => {
                f.write_str("The card is chosen for this round; untick it before you change it.")
            }
            Self::DependedOn(codes) => {
                write!(
                    f,
                    "{} depend on this card; it cannot be deleted.",
                    codes.join(", ")
                )
            }
        }
    }
}

/// Whether `card` may be edited: a Backlog card that is not in the round's selection.
pub fn check_edit(card: &EngineCard) -> Result<(), CardLocked> {
    if card.column != BoardColumn::Backlog {
        return Err(CardLocked::NotInBacklog(card.column));
    }
    if card.selected {
        return Err(CardLocked::Selected);
    }
    Ok(())
}

/// Whether `card` may be deleted from the board `cards`: it may be edited and no other card
/// depends on it.
pub fn check_delete(card: &EngineCard, cards: &[EngineCard]) -> Result<(), CardLocked> {
    check_edit(card)?;
    let dependants: Vec<String> = (cards.iter())
        .filter(|c| c.id != card.id && c.depends_on_codes.contains(&card.code))
        .map(|c| c.code.clone())
        .collect();
    if dependants.is_empty() {
        Ok(())
    } else {
        Err(CardLocked::DependedOn(dependants))
    }
}

const fn label(column: BoardColumn) -> &'static str {
    match column {
        BoardColumn::Backlog => "the Backlog",
        BoardColumn::InProgress => "In progress",
        BoardColumn::ToTest => "To test",
        BoardColumn::HumanReview => "Human review",
        BoardColumn::Done => "Done",
        BoardColumn::Blocked => "Blocked",
    }
}

const fn doing(reason: CardMoveReason) -> &'static str {
    match reason {
        CardMoveReason::Finished => "finished",
        CardMoveReason::Requeued => "put back on the Backlog after a take-back",
        CardMoveReason::SentBackToFix => "sent back to fix",
        CardMoveReason::MergeBlocked => "blocked",
        CardMoveReason::Returned => "returned to the Backlog",
        CardMoveReason::Started => "started",
        CardMoveReason::Checking => "sent to its checker",
        CardMoveReason::FindingsReturned => "given back its checker's findings",
        CardMoveReason::PassedChecks => "sent to Human review as passed",
        CardMoveReason::ChecksNotPassed => "sent to Human review as not passed",
        CardMoveReason::NextRound => "put back for the next round",
        CardMoveReason::Failed => "marked as failed",
        CardMoveReason::SentBack => "sent back from its review",
        CardMoveReason::PrerequisiteBlocked => "blocked by its prerequisite",
    }
}

#[cfg(test)]
mod tests {
    use flow_contracts::CardId;

    use super::*;
    use BoardColumn::{Backlog, Blocked, Done, HumanReview, InProgress, ToTest};
    use CardMoveReason::{
        Checking, ChecksNotPassed, Failed, FindingsReturned, Finished, MergeBlocked, NextRound,
        PassedChecks, PrerequisiteBlocked, Requeued, Returned, SentBack, SentBackToFix, Started,
    };
    use Mover::{Person, Run};

    #[test]
    fn each_reason_moves_from_its_columns_to_its_column_by_its_mover() {
        let wrong = |reason, from| Err(MoveRefused::WrongColumn { reason, from });
        let cases = [
            (Finished, Run, Backlog, Ok(Done)),
            (Finished, Run, HumanReview, Ok(Done)),
            (Finished, Run, Done, Err(MoveRefused::AlreadyThere(Done))),
            (
                Finished,
                Person,
                Backlog,
                Err(MoveRefused::NotYours {
                    reason: Finished,
                    by: Person,
                }),
            ),
            (Requeued, Person, Done, Ok(Backlog)),
            (Requeued, Person, Blocked, wrong(Requeued, Blocked)),
            (SentBackToFix, Run, Blocked, Ok(InProgress)),
            (SentBackToFix, Run, ToTest, wrong(SentBackToFix, ToTest)),
            (MergeBlocked, Run, InProgress, Ok(Blocked)),
            (MergeBlocked, Run, Done, wrong(MergeBlocked, Done)),
            (
                MergeBlocked,
                Run,
                Blocked,
                Err(MoveRefused::AlreadyThere(Blocked)),
            ),
            (Returned, Person, Blocked, Ok(Backlog)),
            (Returned, Person, InProgress, Ok(Backlog)),
            (Returned, Person, Done, wrong(Returned, Done)),
            (
                Returned,
                Person,
                Backlog,
                Err(MoveRefused::AlreadyThere(Backlog)),
            ),
            (
                Returned,
                Run,
                Blocked,
                Err(MoveRefused::NotYours {
                    reason: Returned,
                    by: Run,
                }),
            ),
        ];
        for (reason, by, from, want) in cases {
            assert_eq!(
                check_move(reason, by, from),
                want,
                "{reason:?} by {by:?} from {from:?}"
            );
        }
        // The run's reasons of the card's work: (reason, an allowed start, its target, a
        // refused start); a person may make none of them.
        let run_moves = [
            (SentBackToFix, HumanReview, InProgress, Backlog),
            (Started, Backlog, InProgress, ToTest),
            (Started, Blocked, InProgress, HumanReview),
            (Checking, InProgress, ToTest, Backlog),
            (FindingsReturned, ToTest, InProgress, HumanReview),
            (PassedChecks, InProgress, HumanReview, Backlog),
            (PassedChecks, ToTest, HumanReview, Blocked),
            (ChecksNotPassed, ToTest, HumanReview, Done),
            (NextRound, InProgress, Backlog, HumanReview),
            (NextRound, ToTest, Backlog, Blocked),
            (Failed, HumanReview, Blocked, Done),
            (SentBack, HumanReview, InProgress, ToTest),
            (PrerequisiteBlocked, Backlog, Blocked, Done),
        ];
        for (reason, ok_from, to, bad_from) in run_moves {
            assert_eq!(check_move(reason, Run, ok_from), Ok(to), "{reason:?}");
            assert_eq!(check_move(reason, Run, bad_from), wrong(reason, bad_from));
            let mine = check_move(reason, Person, ok_from);
            assert_eq!(mine, Err(MoveRefused::NotYours { reason, by: Person }));
        }
        let refused = check_move(Failed, Run, Done).err().map(|r| r.to_string());
        assert_eq!(
            refused.as_deref(),
            Some("A card in Done cannot be marked as failed.")
        );
        let refused = check_move(Returned, Person, Done)
            .err()
            .map(|r| r.to_string());
        assert_eq!(
            refused.as_deref(),
            Some("A card in Done cannot be returned to the Backlog.")
        );
    }

    #[test]
    fn only_an_unselected_backlog_card_nothing_depends_on_is_edited_or_deleted() {
        let card = |code: &str, column, selected, deps: &[&str]| EngineCard {
            id: CardId::new(code),
            code: code.to_owned(),
            depends_on_codes: deps.iter().map(|d| (*d).to_owned()).collect(),
            column,
            selected,
        };
        let free = card("C-1", Backlog, false, &[]);
        let board = [free.clone(), card("C-2", Backlog, false, &["C-1"])];
        let cases = [
            (&free, &board[..1], Ok(()), Ok(())),
            (
                &free,
                &board[..],
                Ok(()),
                Err(CardLocked::DependedOn(vec!["C-2".to_owned()])),
            ),
            (
                &card("C-3", Backlog, true, &[]),
                &board[..],
                Err(CardLocked::Selected),
                Err(CardLocked::Selected),
            ),
            (
                &card("C-4", Done, false, &[]),
                &board[..],
                Err(CardLocked::NotInBacklog(Done)),
                Err(CardLocked::NotInBacklog(Done)),
            ),
        ];
        for (c, cards, edit, delete) in cases {
            assert_eq!(check_edit(c), edit, "{}", c.code);
            assert_eq!(check_delete(c, cards), delete, "{}", c.code);
        }
    }
}
