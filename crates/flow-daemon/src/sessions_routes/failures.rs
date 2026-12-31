//! What a session read shows of its failures, on the copy a route answers with: pure, from the
//! session as stored and its checkpoints (no file, no Git, nothing written).
//!
//! A turn shows a failure only while it is `Failed`: its latest failed attempt's own record
//! when that attempt kept one, else the one recorded on the turn unless a later attempt failed
//! without recording one (that attempt's own error then speaks); a failed turn with none
//! recorded (it failed before failures were kept) gets one from its latest failed attempt's
//! error, else from its last activity line. An agent shows its failure only while it is
//! `Failed`. Each card whose latest attempt failed gets that attempt's record in
//! `Session::card_failures`, or its error sorted into its kind when it kept none.

use std::collections::BTreeMap;

use flow_contracts::{
    CardExecutionState, CardId, FailureInfo, Session, SessionCheckpoint, SessionTurn, TurnStatus,
};
use flow_engine::failure_rules::{FailureSignals, classify_failure, failure_from_activity};

pub(super) fn fill_failures(session: &mut Session, checkpoints: &[SessionCheckpoint]) {
    fill_turn_failures(&mut session.turns, checkpoints);
    session.card_failures = card_failures(checkpoints).map(Box::new);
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

/// Each card whose latest attempt failed, with that attempt's record (else its error sorted
/// into its kind).
pub(crate) fn card_failures(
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
        CreateSessionTurnInput, FailureKind, SessionId, TurnId, TurnOutputRequirement,
        TurnOutputSpec,
    };

    use super::*;
    use crate::sessions_db::{build_session_turn, make_turn_activity_item};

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

    #[test]
    fn a_failed_turn_without_a_record_explains_itself_from_what_was_kept() {
        let mut turns = vec![turn(0), turn(1)];
        turns[0].status = TurnStatus::Failed;
        turns[0].activity.push(make_turn_activity_item(
            "The run's work does not follow prometheon/session-adb7a3bd, so it was not put on it"
                .to_owned(),
            5,
        ));
        turns[0].activity.push(make_turn_activity_item(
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
        let cards = card_failures(&[card]).unwrap_or_default();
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
        let cards = card_failures(&[card]).unwrap_or_default();
        let kind = cards.get(&CardId::new("crd_1")).map(|f| f.kind);
        assert_eq!(kind, Some(FailureKind::CliAuth));
    }
}
