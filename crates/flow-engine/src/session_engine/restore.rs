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
/// checkpoint stays running: the caller fails it first when its run is gone.
#[must_use]
pub fn checkpoint_unit(cp: &SessionCheckpoint, seq: u64) -> Unit {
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
        phase,
        seq,
    }
}

#[cfg(test)]
mod tests {
    use flow_contracts::{FlowTurnDef, SessionId};
    use serde_json::json;

    use super::super::{
        decide::{EngineCommand, decide},
        state::{PlannedTurn, SessionState, UnitKey},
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
            verdict_approved: Some(true),
            ended_by: None,
            round,
            base_sha: None,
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
            let unit = checkpoint_unit(&cp(turn, round), seq);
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
}
