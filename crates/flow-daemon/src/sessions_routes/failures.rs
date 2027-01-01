//! What a session read shows of its failures, on the copy a route answers with: pure, from the
//! session as stored and its checkpoints (no file, no Git, nothing written).
//!
//! A turn shows a failure only while it is `Failed`: its latest failed attempt's own record
//! when that attempt kept one, else the one recorded on the turn unless a later attempt failed
//! without recording one (that attempt's own error then speaks); a failed turn with none
//! recorded (it failed before failures were kept) gets one from its latest failed attempt's
//! error, else from its last activity line. An agent shows its failure only while it is
//! `Failed`. Each card whose latest attempt failed and whose last move is the one that failure
//! made gets that attempt's record in `Session::card_failures`, or its error sorted into its kind
//! when it kept none: a card Blocked for another reason, or moved since, is not explained by it
//! (the rule "Needs you" follows, [`blocked_by_failure`]).

use std::collections::BTreeMap;

use flow_contracts::{
    CardExecutionState, CardId, FailureInfo, Session, SessionCheckpoint, SessionEvent, SessionTurn,
    TurnStatus,
};
use flow_engine::{
    attention::blocked_by_failure,
    failure_rules::{FailureSignals, classify_failure, failure_from_activity},
};

/// `moves`: the session's card moves, oldest first (as
/// [`crate::event_store::WorkspaceEventStore::selection_events`] reads them).
pub(super) fn fill_failures(
    session: &mut Session,
    checkpoints: &[SessionCheckpoint],
    moves: &[SessionEvent],
) {
    fill_turn_failures(&mut session.turns, checkpoints);
    session.card_failures = card_failures(checkpoints, moves).map(Box::new);
}

/// Whether a card's attempt failed in `checkpoints`: only then can a card show a failure, and
/// only then are the session's card moves worth reading.
pub(super) fn any_card_failed(checkpoints: &[SessionCheckpoint]) -> bool {
    (checkpoints.iter()).any(|cp| cp.card_id.is_some() && cp.state == CardExecutionState::Failed)
}

/// A session of a list, with its failed turns' failures as one read shows them without its
/// checkpoints: recorded, else from the turn's activity. Pure.
pub(super) fn present_failures(mut session: Session) -> Session {
    fill_turn_failures(&mut session.turns, &[]);
    session
}

fn fill_turn_failures(turns: &mut [SessionTurn], checkpoints: &[SessionCheckpoint]) {
    for turn in turns {
        for agent in &mut turn.agents {
            if agent.status != TurnStatus::Failed {
                agent.failure = None;
            }
        }
        if turn.status != TurnStatus::Failed {
            turn.failure = None;
            continue;
        }
        let latest = (checkpoints.iter())
            .filter(|cp| cp.turn_id == turn.id && cp.state == CardExecutionState::Failed)
            .max_by_key(|cp| cp.updated_at_utc_ms);
        if let Some(own) = latest.and_then(|cp| cp.failure.clone()) {
            turn.failure = Some(own);
            continue;
        }
        let recorded_holds = turn
            .failure
            .as_ref()
            .is_some_and(|f| latest.is_none_or(|cp| cp.updated_at_utc_ms <= f.at_utc_ms));
        if !recorded_holds {
            turn.failure = Some(derived(turn, latest));
        }
    }
}

/// Each card whose latest attempt failed and whose last move in `moves` (the session's card
/// moves, oldest first) is the failed-work move, with that attempt's record (else its error
/// sorted into its kind). The session's Board and its "Needs you" row read the same.
pub(crate) fn card_failures(
    checkpoints: &[SessionCheckpoint],
    moves: &[SessionEvent],
) -> Option<BTreeMap<CardId, FailureInfo>> {
    latest_card_failures(checkpoints).and_then(|failed| blocked_by_failure(failed, moves))
}

/// Each card whose latest attempt failed, with that attempt's record (else its error sorted
/// into its kind).
fn latest_card_failures(
    checkpoints: &[SessionCheckpoint],
) -> Option<BTreeMap<CardId, FailureInfo>> {
    let mut cards: BTreeMap<CardId, &SessionCheckpoint> = BTreeMap::new();
    for cp in checkpoints {
        if let Some(card) = &cp.card_id {
            cards.insert(card.clone(), cp);
        }
    }
    let failed: BTreeMap<CardId, FailureInfo> = (cards.into_iter())
        .filter(|(_, cp)| cp.state == CardExecutionState::Failed)
        .filter_map(|(card, cp)| {
            if let Some(own) = &cp.failure {
                return Some((card, own.clone()));
            }
            let error = cp.error.as_deref().filter(|e| !e.trim().is_empty())?;
            let mut info = from_text(error, cp.updated_at_utc_ms);
            info.run_id.clone_from(&cp.run_id);
            Some((card, info))
        })
        .collect();
    (!failed.is_empty()).then_some(failed)
}

/// The failure of a failed turn that recorded none, from what was kept.
fn derived(turn: &SessionTurn, latest: Option<&SessionCheckpoint>) -> FailureInfo {
    let from_attempt = latest.and_then(|cp| {
        let error = cp.error.as_deref().filter(|e| !e.trim().is_empty())?;
        let mut info = from_text(error, cp.updated_at_utc_ms);
        info.run_id.clone_from(&cp.run_id);
        Some(info)
    });
    from_attempt.unwrap_or_else(|| failure_from_activity(turn))
}

fn from_text(error: &str, at: i64) -> FailureInfo {
    classify_failure(&FailureSignals {
        error: Some(error),
        at_utc_ms: at,
        ..FailureSignals::default()
    })
}

#[cfg(test)]
mod tests {
    use std::{collections::HashMap, num::NonZeroU32};

    use flow_contracts::{
        Actor, BoardColumn, CardMoveReason, CreateSessionTurnInput, FailureKind, SessionId, TurnId,
        TurnOutputRequirement, TurnOutputSpec,
    };

    use super::*;
    use crate::sessions_db::{build_session_turn, make_activity_item_at};

    fn turn(index: u32) -> SessionTurn {
        let input = CreateSessionTurnInput {
            title: format!("Step {index}"),
            round: 1,
            requires: String::new(),
            output_spec: TurnOutputSpec {
                requirement: TurnOutputRequirement::Optional,
                expected_kind: None,
                description: String::new(),
            },
            human_gate: false,
            loop_label: None,
            agent_names: vec!["PM".to_owned()],
        };
        build_session_turn(&SessionId::new("ses_1"), index, input, &HashMap::new())
    }

    fn checkpoint(turn: &TurnId, card: Option<&str>, error: &str, at: i64) -> SessionCheckpoint {
        SessionCheckpoint {
            session_id: SessionId::new("ses_1"),
            turn_id: turn.clone(),
            card_id: card.map(CardId::new),
            attempt: NonZeroU32::MIN,
            state: CardExecutionState::Failed,
            run_id: None,
            output_validation: Vec::new(),
            error: Some(error.to_owned()),
            failure: None,
            verdict_approved: None,
            ended_by: None,
            round: None,
            base_sha: None,
            folder_bases: None,
            updated_at_utc_ms: at,
        }
    }

    /// Card `card` moved into `to` for `reason`.
    fn moved(card: &str, to: BoardColumn, reason: CardMoveReason) -> SessionEvent {
        SessionEvent::CardMoved {
            card_id: CardId::new(card),
            from: BoardColumn::InProgress,
            to,
            by: Actor::System,
            previous_branch_head: None,
            reason: Some(reason),
            comment: None,
        }
    }

    #[test]
    fn a_failed_turn_without_a_record_explains_itself_from_what_was_kept() {
        let mut turns = vec![turn(0), turn(1)];
        turns[0].status = TurnStatus::Failed;
        turns[0].activity.push(make_activity_item_at(
            flow_contracts::ActivityLevel::HeldUp,
            "The run's work does not follow prometheon/session-adb7a3bd, so it was not put on it"
                .to_owned(),
            5,
        ));
        turns[0].activity.push(make_activity_item_at(
            flow_contracts::ActivityLevel::HeldUp,
            "On hold: a step failed; retry it to go on".to_owned(),
            6,
        ));
        // A stale record on a turn that runs again, or on an agent that did not fail, is hidden.
        turns[1].failure = Some(from_text("x", 1));
        turns[1].agents[0].failure = Some(from_text("x", 1));
        fill_turn_failures(&mut turns, &[]);
        let failure = turns[0].failure.as_ref();
        assert_eq!(
            failure.map(|f| f.kind),
            Some(FailureKind::IntegrationRefused)
        );
        assert_eq!(
            failure.and_then(|f| f.hint.as_deref()),
            Some("prometheon/session-adb7a3bd")
        );
        assert!(turns[1].failure.is_none());
        assert!(turns[1].agents[0].failure.is_none());
        let card = checkpoint(
            &turns[1].id,
            Some("crd_1"),
            "the work of a and b conflicts",
            9,
        );
        let failed = [moved("crd_1", BoardColumn::Blocked, CardMoveReason::Failed)];
        let cards = card_failures(&[card], &failed).unwrap_or_default();
        assert_eq!(
            cards.get(&CardId::new("crd_1")).map(|f| f.kind),
            Some(FailureKind::MergeConflict)
        );
    }

    #[test]
    fn a_later_failed_attempt_that_recorded_nothing_replaces_the_older_record() {
        let mut turns = vec![turn(0)];
        let id = turns[0].id.clone();
        turns[0].status = TurnStatus::Failed;
        turns[0].failure = Some(from_text("harness node a exited with status 1", 10));
        let newer = checkpoint(
            &id,
            None,
            "No cards were provided in the output evidence.",
            20,
        );
        fill_turn_failures(&mut turns, std::slice::from_ref(&newer));
        let kind = turns[0].failure.as_ref().map(|f| f.kind);
        assert_eq!(kind, Some(FailureKind::OutputMissing));
        let older = checkpoint(
            &id,
            None,
            "No cards were provided in the output evidence.",
            5,
        );
        turns[0].failure = Some(from_text("harness node a exited with status 1", 10));
        fill_turn_failures(&mut turns, &[older]);
        let kind = turns[0].failure.as_ref().map(|f| f.kind);
        assert_eq!(kind, Some(FailureKind::CliExit));
    }

    #[test]
    fn the_latest_failed_attempt_speaks_with_its_own_record() {
        let mut turns = vec![turn(0)];
        let id = turns[0].id.clone();
        turns[0].status = TurnStatus::Failed;
        turns[0].failure = Some(from_text("harness node a exited with status 1", 10));
        let mut own = checkpoint(&id, None, "harness node a exited with status 1", 20);
        own.failure = Some(from_text("Invalid API key · Please run /login", 20));
        let mut card = checkpoint(
            &id,
            Some("crd_1"),
            "harness node a exited with status 1",
            20,
        );
        card.failure.clone_from(&own.failure);
        fill_turn_failures(&mut turns, std::slice::from_ref(&own));
        let kind = turns[0].failure.as_ref().map(|f| f.kind);
        assert_eq!(kind, Some(FailureKind::CliAuth));
        let failed = [moved("crd_1", BoardColumn::Blocked, CardMoveReason::Failed)];
        let cards = card_failures(&[card], &failed).unwrap_or_default();
        let kind = cards.get(&CardId::new("crd_1")).map(|f| f.kind);
        assert_eq!(kind, Some(FailureKind::CliAuth));
    }

    #[test]
    fn a_card_shows_its_failed_attempt_only_while_that_failure_blocked_it() {
        // Three cards whose latest attempt failed: crd_1's failed work blocked it; crd_2 was
        // blocked for a lost prerequisite (its cut run saved as a failed attempt); crd_3 failed,
        // then a person returned it to the Backlog. Only crd_1's failure says why it waits, on
        // the Board as on "Needs you".
        let id = turn(0).id;
        let cards = ["crd_1", "crd_2", "crd_3"];
        let checkpoints = cards.map(|c| checkpoint(&id, Some(c), "harness node a exited", 9));
        let moves = [
            moved("crd_1", BoardColumn::InProgress, CardMoveReason::Started),
            moved("crd_1", BoardColumn::Blocked, CardMoveReason::Failed),
            moved(
                "crd_2",
                BoardColumn::Blocked,
                CardMoveReason::PrerequisiteBlocked,
            ),
            moved("crd_3", BoardColumn::Blocked, CardMoveReason::Failed),
            moved("crd_3", BoardColumn::Backlog, CardMoveReason::Returned),
        ];
        let shown = card_failures(&checkpoints, &moves).unwrap_or_default();
        assert_eq!(
            shown.keys().map(CardId::as_str).collect::<Vec<_>>(),
            ["crd_1"]
        );
        let other_reasons = card_failures(&checkpoints, &moves[2..]);
        assert!(other_reasons.is_none(), "no failure blocks a card");
        assert!(any_card_failed(&checkpoints));
        let mut turn_only = checkpoint(&id, None, "harness node a exited", 9);
        assert!(!any_card_failed(std::slice::from_ref(&turn_only)));
        turn_only.card_id = Some(CardId::new("crd_1"));
        turn_only.state = CardExecutionState::Running;
        assert!(!any_card_failed(&[turn_only]));
    }
}
