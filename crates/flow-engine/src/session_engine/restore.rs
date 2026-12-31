//! Restoring the engine state from what the store kept: each checkpoint, verdict and completed
//! turn keeps the round it happened in, so a rebuild in a later round never counts them as
//! work of this round.

use std::{collections::BTreeMap, num::NonZeroU32};

use flow_contracts::{
    CardExecutionState as Cp, SessionCheckpoint, SessionEvent, SessionStatus, TurnId, TurnStatus,
};

use super::{
    rounds::fold_round_end,
    state::{Unit, UnitPhase},
};

/// What the session's event log says about rounds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LoggedRounds {
    /// The current round; 0 before the first one started.
    pub round: u32,
    /// The round in which each turn last completed.
    pub completed: BTreeMap<TurnId, u32>,
    /// How the session ended, once it did; `None` again after a `SessionReopened`.
    pub ended: Option<SessionStatus>,
    /// The latest round a `RoundEnded` ended.
    pub ended_round: Option<u32>,
    /// Rounds in a row that ended `Failed`.
    pub failed_in_a_row: u32,
    /// The round after which the person asked the session to stop.
    pub stop_after: Option<u32>,
}

/// Reads the rounds of the session's events, in log order.
pub fn logged_rounds<'a>(events: impl IntoIterator<Item = &'a SessionEvent>) -> LoggedRounds {
    let mut out = LoggedRounds::default();
    for event in events {
        if let SessionEvent::RoundStarted { round } = event {
            out.round = out.round.max(*round);
        } else if let SessionEvent::TurnFinished {
            turn_id,
            status: TurnStatus::Done,
        } = event
        {
            out.completed.insert(turn_id.clone(), out.round);
        } else if let SessionEvent::SessionFinished { status } = event {
            out.ended = Some(*status);
        } else if let SessionEvent::SessionReopened { .. } = event {
            // Only a reopening logged after the last finish makes the session go on again.
            out.ended = None;
        } else if let SessionEvent::RoundEnded { round, ending, .. } = event {
            fold_round_end(
                &mut out.ended_round,
                &mut out.failed_in_a_row,
                *round,
                *ending,
            );
        } else if let SessionEvent::StopAsked { round, .. } = event {
            out.stop_after = Some(*round);
        }
    }
    out
}

/// The unit a stored checkpoint stands for, in the round it ran in (round 0, never current,
/// when the checkpoint did not record one). `seq` is its place in start order. A `running`
/// checkpoint stays running: the caller fails it first when its run is gone. `asked`: the
/// unit has pending questions, so it is [`UnitPhase::Asked`] whatever the checkpoint says (a
/// `pending` one: in the attempt before it), as it was when its run asked.
#[must_use]
pub fn checkpoint_unit(cp: &SessionCheckpoint, seq: u64, asked: bool) -> Unit {
    let (attempt, phase, checks) = match cp.state {
        Cp::Succeeded | Cp::Skipped => (cp.attempt, UnitPhase::Succeeded, 1),
        Cp::Failed => (cp.attempt, UnitPhase::Failed, 1),
        Cp::Running => {
            let checks = u32::try_from(cp.output_validation.len()).unwrap_or(u32::MAX);
            (cp.attempt, UnitPhase::Running, checks)
        }
        // A retry asked for: it starts as the next attempt.
        Cp::Pending => {
            let before = NonZeroU32::new(cp.attempt.get().saturating_sub(1));
            (before.unwrap_or(NonZeroU32::MIN), UnitPhase::Retry, 1)
        }
    };
    Unit {
        attempt,
        round: cp.round.unwrap_or(0),
        checks,
        phase: if asked { UnitPhase::Asked } else { phase },
        seq,
    }
}

#[cfg(test)]
mod tests {
    use flow_contracts::{FlowTurnDef, SessionId};
    use serde_json::json;

    use super::super::{
        decide::{EngineCommand, decide},
        state::{EngineEvent, PlannedTurn, SessionState, UnitKey, apply},
    };
    use super::*;

    #[test]
    fn a_rebuild_in_a_later_round_keeps_each_record_in_its_own_round() -> Result<(), String> {
        let step =
            |id: &str, order: u32, extra: serde_json::Value| -> Result<PlannedTurn, String> {
                let mut def =
                    json!({ "id": id, "order_index": order, "title": id, "description": "" });
                def.as_object_mut().into_iter().for_each(|d| {
                    d.extend(extra.as_object().cloned().unwrap_or_default());
                });
                let step: FlowTurnDef = serde_json::from_value(def).map_err(|e| e.to_string())?;
                let turn_id = TurnId::new(format!("trn_{id}"));
                Ok(PlannedTurn { turn_id, step })
            };
        let (build, review) = (TurnId::new("trn_build"), TurnId::new("trn_review"));
        let log = [
            SessionEvent::RoundStarted { round: 1 },
            SessionEvent::TurnFinished {
                turn_id: build.clone(),
                status: TurnStatus::Done,
            },
            SessionEvent::RoundStarted { round: 2 },
        ];
        let logged = logged_rounds(&log);
        assert_eq!((logged.round, logged.completed.get(&build)), (2, Some(&1)));
        let cp = |turn: &TurnId, round: Option<u32>| SessionCheckpoint {
            session_id: SessionId::new("ses_1"),
            turn_id: turn.clone(),
            card_id: None,
            attempt: NonZeroU32::MIN,
            state: Cp::Succeeded,
            run_id: None,
            output_validation: Vec::new(),
            error: None,
            failure: None,
            verdict_approved: Some(true),
            ended_by: None,
            round,
            base_sha: None,
            folder_bases: None,
            updated_at_utc_ms: 0,
        };
        let turns = vec![
            step("build", 1, json!({}))?,
            step("review", 2, json!({ "output_kind": "Verdict" }))?,
        ];
        let mut s = SessionState::new(turns, NonZeroU32::MIN.saturating_add(1));
        s.round = logged.round;
        s.completed = logged.completed;
        for (seq, (turn, round)) in (0u64..).zip([(&build, Some(1)), (&review, None)]) {
            let unit = checkpoint_unit(&cp(turn, round), seq, false);
            assert_eq!(unit.round, round.unwrap_or(0));
            let key = UnitKey {
                turn_id: turn.clone(),
                card_id: None,
                attempt: unit.attempt,
            };
            s.verdicts.insert(key, true);
            s.units.insert((turn.clone(), None), unit);
        }
        // Round 1's completion, attempt and verdict are not this round's: build runs again.
        let restart = EngineCommand::StartTurn {
            key: UnitKey {
                turn_id: build,
                card_id: None,
                attempt: NonZeroU32::MIN.saturating_add(1),
            },
            step_id: "build".into(),
            round: 2,
        };
        assert_eq!(decide(&s), [restart]);
        Ok(())
    }

    /// A unit with pending questions is restored as asked whatever its checkpoint says, in the
    /// attempt whose run asked: as the live session had it, so both decide the same.
    #[test]
    fn a_unit_with_pending_questions_is_restored_as_it_was_when_it_asked() -> Result<(), String> {
        let def = json!({ "id": "spec", "order_index": 1, "title": "spec", "description": "" });
        let step: FlowTurnDef = serde_json::from_value(def).map_err(|e| e.to_string())?;
        let turn_id = TurnId::new("trn_spec");
        let fresh = || {
            let turns = vec![PlannedTurn {
                turn_id: turn_id.clone(),
                step: step.clone(),
            }];
            SessionState::new(turns, NonZeroU32::MIN)
        };
        let key = UnitKey {
            turn_id: turn_id.clone(),
            card_id: None,
            attempt: NonZeroU32::MIN,
        };
        let mut live = fresh();
        for event in [
            EngineEvent::RoundStarted { round: 1 },
            EngineEvent::TurnStarted { key: key.clone() },
            EngineEvent::QuestionsAsked { key },
        ] {
            live = apply(live, &event).map_err(|e| format!("{e:?}"))?;
        }
        let next = NonZeroU32::MIN.saturating_add(1);
        // The asking run's checkpoint, still running or cut, or the next attempt already asked.
        for (state, attempt) in [
            (Cp::Running, NonZeroU32::MIN),
            (Cp::Failed, NonZeroU32::MIN),
            (Cp::Pending, next),
        ] {
            let cp = SessionCheckpoint {
                session_id: SessionId::new("ses_1"),
                turn_id: turn_id.clone(),
                card_id: None,
                attempt,
                state,
                run_id: None,
                output_validation: Vec::new(),
                error: None,
                failure: None,
                verdict_approved: None,
                ended_by: None,
                round: Some(1),
                base_sha: None,
                folder_bases: None,
                updated_at_utc_ms: 0,
            };
            let mut restored = fresh();
            restored.round = 1;
            let unit = checkpoint_unit(&cp, 0, true);
            let live_unit = live.units.get(&(turn_id.clone(), None)).ok_or("unit")?;
            let phase = |u: &Unit| (u.phase.clone(), u.attempt, u.round, u.seq);
            assert_eq!(phase(&unit), phase(live_unit), "{state:?}");
            restored.units.insert((turn_id.clone(), None), unit);
            assert_eq!(decide(&restored), decide(&live), "{state:?}");
        }
        Ok(())
    }
}
