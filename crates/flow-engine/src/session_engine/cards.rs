//! Pure rules of a board card (HC7, zero I/O, no clock): which column change is legal for which
//! reason and who makes it, and whether the run holds a card so that a person may not edit or
//! delete it. The session driver asks [`check_move`] with the column the store holds before it
//! writes a move, and [`check_edit`] / [`check_delete`] with its engine state.

use std::fmt;

use flow_contracts::{
    BoardColumn, CardId, CardKind, CardMoveReason, SessionCard, session_runtime::GateDecision,
};

use super::state::SessionState;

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

/// Where a move for `reason` puts a card of `kind` in `from`, made by `by`, or why it is
/// refused. A `CardKind::Integration` card allows only the moves of a round's integration and
/// of a refused merge of approved fixes (all by `Mover::Run`): `InProgress | HumanReview |
/// Blocked -> Done` (`Finished`), `InProgress -> HumanReview` (`PassedChecks`), `HumanReview ->
/// InProgress` (`SentBack`), `HumanReview | Blocked -> InProgress` (`SentBackToFix`),
/// `InProgress | HumanReview -> Blocked` (`MergeBlocked`), and `InProgress -> Backlog`
/// (`NextRound`). Every other kind uses the standard board rules.
pub fn check_move_for(
    kind: CardKind,
    reason: CardMoveReason,
    by: Mover,
    from: BoardColumn,
) -> Result<BoardColumn, MoveRefused> {
    use BoardColumn::{Backlog, Blocked, Done, HumanReview, InProgress, ToTest};
    let not_done_or_blocked = !matches!(from, Done | Blocked);
    let in_loop = matches!(from, InProgress | ToTest);
    // For each reason: the columns it moves a card from, the column it moves it to, and who.
    let (allowed_from, to, mover) = match kind {
        CardKind::Integration => match reason {
            CardMoveReason::Finished => (
                matches!(from, InProgress | HumanReview | Blocked),
                Done,
                Mover::Run,
            ),
            CardMoveReason::PassedChecks => (from == InProgress, HumanReview, Mover::Run),
            CardMoveReason::SentBack => (from == HumanReview, InProgress, Mover::Run),
            CardMoveReason::SentBackToFix => (
                matches!(from, Blocked | HumanReview),
                InProgress,
                Mover::Run,
            ),
            CardMoveReason::MergeBlocked => (
                matches!(from, InProgress | HumanReview),
                Blocked,
                Mover::Run,
            ),
            CardMoveReason::NextRound => (from == InProgress, Backlog, Mover::Run),
            CardMoveReason::Requeued | CardMoveReason::Returned => (false, Backlog, Mover::Person),
            CardMoveReason::Started | CardMoveReason::FindingsReturned => {
                (false, InProgress, Mover::Run)
            }
            CardMoveReason::Failed | CardMoveReason::PrerequisiteBlocked => {
                (false, Blocked, Mover::Run)
            }
            CardMoveReason::Checking => (false, ToTest, Mover::Run),
            CardMoveReason::ChecksNotPassed => (false, HumanReview, Mover::Run),
        },
        CardKind::Work | CardKind::Regression | CardKind::ConflictFix | CardKind::FollowUp => {
            match reason {
                CardMoveReason::Finished => (from != Done, Done, Mover::Run),
                CardMoveReason::Requeued => (from == Done, Backlog, Mover::Person),
                // From To test too: an ungated line that ends at a review sends the card back
                // from there when its re-test fails on the combined code.
                CardMoveReason::SentBackToFix => (
                    matches!(from, Blocked | HumanReview | ToTest),
                    InProgress,
                    Mover::Run,
                ),
                CardMoveReason::MergeBlocked => (not_done_or_blocked, Blocked, Mover::Run),
                CardMoveReason::Returned => {
                    (!matches!(from, Done | Backlog), Backlog, Mover::Person)
                }
                CardMoveReason::Started => (
                    matches!(from, Backlog | Blocked | ToTest),
                    InProgress,
                    Mover::Run,
                ),
                CardMoveReason::Checking => (from == InProgress, ToTest, Mover::Run),
                CardMoveReason::FindingsReturned => (from == ToTest, InProgress, Mover::Run),
                CardMoveReason::PassedChecks | CardMoveReason::ChecksNotPassed => {
                    (in_loop, HumanReview, Mover::Run)
                }
                CardMoveReason::NextRound => (in_loop, Backlog, Mover::Run),
                CardMoveReason::Failed | CardMoveReason::PrerequisiteBlocked => {
                    (not_done_or_blocked, Blocked, Mover::Run)
                }
                CardMoveReason::SentBack => (from == HumanReview, InProgress, Mover::Run),
            }
        }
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

/// Where a move for `reason` puts a work card in `from`, made by `by`, or why it is refused.
/// A Done card moves only when a taken-back card is put back (the caller has checked its
/// taken-back mark); a person moves a card only back to the Backlog.
pub fn check_move(
    reason: CardMoveReason,
    by: Mover,
    from: BoardColumn,
) -> Result<BoardColumn, MoveRefused> {
    check_move_for(CardKind::Work, reason, by, from)
}

/// Why a person may not edit or delete a card. `Display` is one plain sentence a route can
/// show, naming only what the person can do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CardLocked {
    /// Only a Backlog card is edited or deleted.
    NotInBacklog(BoardColumn),
    /// A unit of this round works on it.
    Working,
    /// This round's selection chose it; its work has not started yet.
    Chosen,
    /// Other cards wait for it (their codes).
    DependedOn(Vec<String>),
}

impl fmt::Display for CardLocked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotInBacklog(BoardColumn::Done) => {
                f.write_str("The card is Done; it is no longer changed.")
            }
            Self::NotInBacklog(column) => write!(
                f,
                "The card is in {}; return it to the Backlog to change it.",
                label(*column)
            ),
            Self::Working => f.write_str(
                "The run is working on this card; return it to the Backlog to change it.",
            ),
            Self::Chosen => {
                f.write_str("Return the card to the Backlog first; it is planned for this round.")
            }
            Self::DependedOn(codes) => write!(
                f,
                "Cards that wait for this card: {}. It is not deleted while they do.",
                codes.join(", ")
            ),
        }
    }
}

/// Whether a unit of this round works on the card, one of the round's open cards (selected,
/// not Done, not returned).
#[must_use]
pub fn in_work(state: &SessionState, card_id: &CardId) -> bool {
    let round = state.round;
    state.open_cards().any(|c| &c.id == card_id)
        && (state.units.iter()).any(|((_, c), u)| c.as_ref() == Some(card_id) && u.round == round)
}

/// Whether a person may edit `card` (as stored), or why the run holds it. `run` is the engine's
/// state of a session whose run goes on, `None` for a draft or an ended session (nothing held).
/// A card is held when it is not in the Backlog, or it is one of the round's open cards and a
/// unit of this round works on it or this round's selection gate chose it. `selected` alone
/// says nothing: it is true for every card of a flow with no selection gate and after a return.
pub fn check_edit(card: &SessionCard, run: Option<&SessionState>) -> Result<(), CardLocked> {
    if card.column != BoardColumn::Backlog {
        return Err(CardLocked::NotInBacklog(card.column));
    }
    let Some(state) = run else {
        return Ok(());
    };
    if in_work(state, &card.id) {
        return Err(CardLocked::Working);
    }
    let open = state.open_cards().any(|c| c.id == card.id);
    let chosen = state.gates.iter().any(|g| {
        g.round == state.round
            && matches!(&g.decision, Some(GateDecision::Select { item_ids }) if item_ids.contains(&card.id.0))
    });
    if open && chosen {
        Err(CardLocked::Chosen)
    } else {
        Ok(())
    }
}

/// Whether a person may change what `card` asks of its agents (its brief and its acceptance
/// criteria) alone: at any time until it is Done. A run reads the card once, when it starts
/// (`asks_read_hash`): a card whose change that run did not see runs again with it before it
/// is Done ([`asks_changed`]).
pub fn check_ask_edit(card: &SessionCard) -> Result<(), CardLocked> {
    if card.column == BoardColumn::Done {
        return Err(CardLocked::NotInBacklog(BoardColumn::Done));
    }
    Ok(())
}

/// What `card` asks of its agents, its brief and acceptance criteria, as a hash: a run of the
/// card keeps it when it reads the card, so a change after that is known.
#[must_use]
pub fn asks_hash(card: &SessionCard) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(card.brief.as_bytes());
    hasher.update(&[0]);
    hasher.update(
        card.acceptance_criteria
            .as_deref()
            .unwrap_or_default()
            .as_bytes(),
    );
    hasher.finalize().to_hex().to_string()
}

/// Whether what `card` asks changed after its last run read it (`asks_read_hash`): that work
/// did not see it. False for a card no run read yet, and for one in the Backlog or Done (its
/// next run reads it, or it changes no more).
#[must_use]
pub fn asks_changed(card: &SessionCard) -> bool {
    !matches!(card.column, BoardColumn::Backlog | BoardColumn::Done)
        && (card.asks_read_hash.as_deref()).is_some_and(|read| read != asks_hash(card))
}

/// Whether a person may delete `card` from the board `cards`: they may edit it and no other
/// card waits for its code (unless another card keeps that code).
pub fn check_delete(
    card: &SessionCard,
    cards: &[SessionCard],
    run: Option<&SessionState>,
) -> Result<(), CardLocked> {
    check_edit(card, run)?;
    let others = || cards.iter().filter(|c| c.id != card.id);
    if others().any(|c| c.code == card.code) {
        return Ok(());
    }
    let waiting: Vec<String> = others()
        .filter(|c| c.depends_on_codes.contains(&card.code))
        .map(|c| c.code.clone())
        .collect();
    if waiting.is_empty() {
        Ok(())
    } else {
        Err(CardLocked::DependedOn(waiting))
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
            // A re-test that failed where an ungated line ends at a review.
            (SentBackToFix, Run, ToTest, Ok(InProgress)),
            (SentBackToFix, Run, Done, wrong(SentBackToFix, Done)),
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
            (Started, Backlog, InProgress, Done),
            (Started, ToTest, InProgress, HumanReview),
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

    /// The run holds a card that is not in the Backlog, one a unit of this round works on and
    /// one this round's selection chose; a card waiting for its turn in a flow with no selection
    /// gate, a returned card and one an earlier round chose are free, and so is every Backlog
    /// card with no run going on.
    #[test]
    fn the_run_holds_only_the_cards_it_works_on_or_chose_this_round() -> Result<(), String> {
        use std::num::NonZeroU32;

        use flow_contracts::{GateKind, SessionId, TurnId, session_runtime::GateId};

        use super::super::{
            gates::EngineGate,
            state::{EngineCard, Unit, UnitPhase},
        };
        use flow_contracts::session_runtime::OpenGate;

        let stored = |code: &str, column: &str, deps: &[&str]| -> Result<SessionCard, String> {
            serde_json::from_value(serde_json::json!({
                "id": code, "session_id": "ses_1", "code": code, "title": code, "brief": "",
                "column": column, "group_name": null, "tags": [], "depends_on_codes": deps,
                "author_name": "u", "round": 0, "iteration": 0, "max_iterations": 1,
                "size": "M", "branch_name": null, "commits_count": 0,
                "passed_qa_first_try": false, "sent_back_count": 0, "total_tokens": 0,
                "updated_at_utc_ms": 0,
            }))
            .map_err(|e| e.to_string())
        };
        let gate = |round, chosen: &str| EngineGate {
            gate: OpenGate {
                gate_id: GateId::new(format!("gat_{round}")),
                session_id: SessionId::new("ses_1"),
                kind: GateKind::SelectItems,
                version: NonZeroU32::MIN,
                prompt: String::new(),
                turn_id: None,
                card_id: None,
                node_id: None,
                opened_at_utc_ms: 1,
                closed_note: None,
                run_id: None,
                sends_back: None,
            },
            round,
            decision: Some(GateDecision::Select {
                item_ids: vec![chosen.to_owned()],
            }),
        };
        let unit = |card: &str, round| {
            let at = (TurnId::new("trn_build"), Some(CardId::new(card)));
            let phase = UnitPhase::Running;
            let unit = Unit {
                attempt: NonZeroU32::MIN,
                round,
                checks: 0,
                phase,
                seq: 0,
            };
            (at, unit)
        };
        let mut run = SessionState::new(Vec::new(), NonZeroU32::MIN);
        run.round = 2;
        for code in [
            "waits", "runs", "returned", "chosen", "earlier", "needed", "needs",
        ] {
            run.cards.push(EngineCard {
                id: CardId::new(code),
                code: code.to_owned(),
                depends_on_codes: Vec::new(),
                column: Backlog,
                selected: true,
                kind: CardKind::Work,
                chat_draft: false,
            });
        }
        run.units.extend([unit("runs", 2), unit("returned", 0)]);
        run.returned.insert(CardId::new("returned"));
        run.gates.extend([gate(1, "earlier"), gate(2, "chosen")]);
        let board = [
            stored("needed", "Backlog", &[])?,
            stored("needs", "Backlog", &["needed"])?,
        ];
        let cases = [
            ("waits", "Backlog", Some(&run), Ok(())),
            ("runs", "Backlog", Some(&run), Err(CardLocked::Working)),
            ("runs", "Backlog", None, Ok(())),
            ("returned", "Backlog", Some(&run), Ok(())),
            ("chosen", "Backlog", Some(&run), Err(CardLocked::Chosen)),
            ("earlier", "Backlog", Some(&run), Ok(())),
            ("done", "Done", None, Err(CardLocked::NotInBacklog(Done))),
            (
                "blocked",
                "Blocked",
                Some(&run),
                Err(CardLocked::NotInBacklog(Blocked)),
            ),
        ];
        for (code, column, state, want) in cases {
            let card = stored(code, column, &[])?;
            assert_eq!(check_edit(&card, state), want, "edit {code}");
            assert_eq!(check_delete(&card, &board, state), want, "delete {code}");
            // What a card asks changes while it is held, until it is Done.
            let asks = if column == "Done" { want } else { Ok(()) };
            assert_eq!(check_ask_edit(&card), asks, "ask {code}");
        }
        let waited_for = Err(CardLocked::DependedOn(vec!["needs".to_owned()]));
        assert_eq!(check_delete(&board[0], &board, Some(&run)), waited_for);
        // Another card keeps the code: nothing waits for this one alone.
        let mut twin = board.to_vec();
        twin.push(stored("twin", "Backlog", &[])?);
        if let Some(t) = twin.get_mut(2) {
            t.code = "needed".to_owned();
        }
        assert_eq!(check_delete(&board[0], &twin, Some(&run)), Ok(()));
        let done = CardLocked::NotInBacklog(Done).to_string();
        assert_eq!(done, "The card is Done; it is no longer changed.");
        let chosen = CardLocked::Chosen.to_string();
        assert_eq!(
            chosen,
            "Return the card to the Backlog first; it is planned for this round."
        );
        Ok(())
    }

    #[test]
    fn integration_card_allows_only_its_integration_and_merge_refusal_moves() {
        let reasons = [
            Finished,
            Requeued,
            SentBackToFix,
            MergeBlocked,
            Returned,
            Started,
            Checking,
            FindingsReturned,
            PassedChecks,
            ChecksNotPassed,
            NextRound,
            Failed,
            SentBack,
            PrerequisiteBlocked,
        ];
        let columns = [Backlog, InProgress, ToTest, HumanReview, Done, Blocked];
        let allowed = [
            (Finished, Run, InProgress, Done),
            (PassedChecks, Run, InProgress, HumanReview),
            (SentBack, Run, HumanReview, InProgress),
            (Finished, Run, HumanReview, Done),
            (Finished, Run, Blocked, Done),
            (SentBackToFix, Run, HumanReview, InProgress),
            (SentBackToFix, Run, Blocked, InProgress),
            (MergeBlocked, Run, InProgress, Blocked),
            (MergeBlocked, Run, HumanReview, Blocked),
            (NextRound, Run, InProgress, Backlog),
        ];
        let mut got = Vec::new();
        for reason in reasons {
            for by in [Run, Person] {
                for from in columns {
                    if let Ok(to) = check_move_for(CardKind::Integration, reason, by, from) {
                        got.push((reason, by, from, to));
                    }
                }
            }
        }
        assert_eq!(got.len(), allowed.len(), "{got:?}");
        for item in allowed {
            assert!(got.contains(&item), "missing {item:?} in {got:?}");
        }
        // Other kinds keep the standard board move rules.
        for kind in [
            CardKind::Work,
            CardKind::Regression,
            CardKind::ConflictFix,
            CardKind::FollowUp,
        ] {
            assert_eq!(check_move_for(kind, Started, Run, Backlog), Ok(InProgress));
            assert_eq!(
                check_move_for(kind, Returned, Person, InProgress),
                Ok(Backlog)
            );
        }
    }

    /// A card whose brief or criteria changed after its run read them says so until a run reads
    /// them again; one no run read, or in the Backlog or Done, does not.
    #[test]
    fn a_card_says_what_it_asks_changed_after_its_run_read_it() -> Result<(), String> {
        let read: SessionCard = serde_json::from_value(serde_json::json!({
            "id": "crd_1", "session_id": "ses_1", "code": "C-1", "title": "C-1", "brief": "A",
            "acceptance_criteria": "It works", "column": "InProgress", "group_name": null,
            "tags": [], "depends_on_codes": [], "author_name": "u", "round": 1, "iteration": 0,
            "max_iterations": 1, "size": "M", "branch_name": null, "commits_count": 0,
            "passed_qa_first_try": false, "sent_back_count": 0, "total_tokens": 0,
            "updated_at_utc_ms": 0,
        }))
        .map_err(|e| e.to_string())?;
        assert!(!asks_changed(&read), "no run read it yet");
        let read = SessionCard {
            asks_read_hash: Some(asks_hash(&read)),
            ..read
        };
        assert!(!asks_changed(&read));
        let edited = SessionCard {
            acceptance_criteria: Some("It works\nIt is fast".to_owned()),
            ..read.clone()
        };
        assert!(asks_changed(&edited));
        let rewritten = SessionCard {
            brief: "A longer brief".to_owned(),
            ..read
        };
        assert!(asks_changed(&rewritten));
        for column in [Backlog, Done] {
            assert!(!asks_changed(&SessionCard {
                column,
                ..edited.clone()
            }));
        }
        Ok(())
    }
}
