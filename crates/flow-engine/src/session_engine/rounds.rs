//! Repeating rounds (ROUND-02): which repeat a session runs, its plan of rounds, the checks of a
//! flow's `repeat`, what happens after a step (a rule, the last round, a limit, a stop) and what
//! a repeating session does once a round has nothing left to run. Pure: no clock and no I/O;
//! the driver hands in the time and the tokens it counted.

use std::num::NonZeroU32;

use flow_contracts::{
    BREAK_RULES_MAX, FAILED_ROUNDS_IN_A_ROW_MAX, FlowRepeat, LimitKind, OnFailedStep,
    REPEAT_MAX_DELAY_SECS, REPEAT_MAX_ROUNDS, RepeatMode, RoundEnding, RuleEnds, SessionStatus,
    StopCause, StopWhen, session_runtime::SessionGuardLimits,
};

use super::{
    decide::EngineCommand,
    lifecycle::{GuardUsage, guard_breach},
    state::{SessionState, UnitPhase},
};

/// What a session that repeats runs: how many rounds, how it ends after the last one, the wait
/// between two rounds, what a failed step does and the session's limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoundPlan {
    pub max_rounds: NonZeroU32,
    /// `Completed` after the last of "once" or "N rounds"; `StoppedAtLimit` at the cap of
    /// "until stopped".
    pub at_last: SessionStatus,
    pub delay_ms: u64,
    pub on_failed: OnFailedStep,
    pub max_duration_ms: Option<u64>,
    pub max_tokens: Option<u64>,
}

/// The repeat a session runs with and the rounds it plans: a repeating session counts its rounds
/// from its repeat plan only; otherwise the start's rounds, else the flow's, else one. The one
/// reading of both, for the session driver and the settings snapshot.
#[must_use]
pub fn planned_rounds<'a>(
    flow: &'a flow_contracts::FlowConfigFile,
    start_rounds: Option<NonZeroU32>,
    start_repeat: Option<&'a FlowRepeat>,
) -> (Option<&'a FlowRepeat>, NonZeroU32) {
    let flow_rounds = flow.settings.as_ref().and_then(|s| s.max_rounds);
    let unrepeated = start_rounds.or(flow_rounds).unwrap_or(NonZeroU32::MIN);
    let repeat = resolved_repeat(flow.repeat.as_ref(), start_repeat);
    (
        repeat,
        repeat.map_or(unrepeated, |r| round_plan(r).max_rounds),
    )
}

/// The start's repeat when it sent one (it replaces the flow's whole), else the flow's.
#[must_use]
pub fn resolved_repeat<'a>(
    flow: Option<&'a FlowRepeat>,
    start: Option<&'a FlowRepeat>,
) -> Option<&'a FlowRepeat> {
    start.or(flow)
}

/// Once: 1 round, `Completed`. Rounds: `count`, `Completed`. UntilStopped: `max_rounds`,
/// `StoppedAtLimit`.
#[must_use]
pub fn round_plan(repeat: &FlowRepeat) -> RoundPlan {
    let (max_rounds, at_last) = match repeat.mode {
        RepeatMode::Once => (NonZeroU32::MIN, SessionStatus::Completed),
        RepeatMode::Rounds { count } => (count, SessionStatus::Completed),
        RepeatMode::UntilStopped { max_rounds } => (max_rounds, SessionStatus::StoppedAtLimit),
    };
    RoundPlan {
        max_rounds,
        at_last,
        delay_ms: u64::from(repeat.delay_secs.unwrap_or(0)).saturating_mul(1000),
        on_failed: repeat.on_failed_step.unwrap_or_default(),
        max_duration_ms: repeat.max_duration_ms,
        max_tokens: repeat.max_tokens,
    }
}

/// What is wrong with a flow's (or a start's) repeat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepeatProblem {
    TooManyRounds,
    DelayTooLong,
    /// A limit of 0, with the name of its field.
    LimitZero(&'static str),
    WithCards,
    TooManyRules,
}

impl RepeatProblem {
    /// The diagnostic code of the problem.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::TooManyRounds => "repeat_rounds_too_many",
            Self::DelayTooLong => "repeat_delay_too_long",
            Self::LimitZero(_) => "repeat_limit_zero",
            Self::WithCards => "repeat_with_cards",
            Self::TooManyRules => "break_rules_too_many",
        }
    }
}

/// The problems of `repeat`, in the order rounds, wait, time limit, token limit, a per-card step
/// (a flow with one cannot repeat), the number of rules.
#[must_use]
pub fn repeat_problems(repeat: &FlowRepeat, has_per_card_step: bool) -> Vec<RepeatProblem> {
    let rules = repeat.rules.as_ref().map_or(0, Vec::len);
    [
        (
            round_plan(repeat).max_rounds.get() > REPEAT_MAX_ROUNDS,
            RepeatProblem::TooManyRounds,
        ),
        (
            repeat.delay_secs.is_some_and(|d| d > REPEAT_MAX_DELAY_SECS),
            RepeatProblem::DelayTooLong,
        ),
        (
            repeat.max_duration_ms == Some(0),
            RepeatProblem::LimitZero("max_duration_ms"),
        ),
        (
            repeat.max_tokens == Some(0),
            RepeatProblem::LimitZero("max_tokens"),
        ),
        (has_per_card_step, RepeatProblem::WithCards),
        (rules > BREAK_RULES_MAX, RepeatProblem::TooManyRules),
    ]
    .into_iter()
    .filter_map(|(bad, problem)| bad.then_some(problem))
    .collect()
}

/// The sentence a person reads for `problem`.
#[must_use]
pub fn repeat_problem_text(problem: &RepeatProblem) -> String {
    match problem {
        RepeatProblem::TooManyRounds => format!(
            "A flow repeats at most {} rounds.",
            grouped(u64::from(REPEAT_MAX_ROUNDS))
        ),
        RepeatProblem::DelayTooLong => format!(
            "The wait between rounds is at most {}.",
            duration_text(u64::from(REPEAT_MAX_DELAY_SECS).saturating_mul(1000))
        ),
        RepeatProblem::LimitZero(_) => "A limit of 0 would stop the session before it starts. \
             Leave it empty for no limit."
            .to_owned(),
        RepeatProblem::WithCards => "A flow with a step that runs once per card cannot repeat: \
             its rounds already go on while cards are left."
            .to_owned(),
        RepeatProblem::TooManyRules => format!("A flow has at most {BREAK_RULES_MAX} break rules."),
    }
}

/// How round `round` ended, read from the state: the person stopped the session at a gate, a
/// rule or a stop ended it (`RoundEnded` applied), a unit failed for good, or every step is done.
#[must_use]
pub fn round_ending(state: &SessionState, round: u32) -> RoundEnding {
    if state.stopped {
        RoundEnding::Stopped
    } else if state.ended_round == Some(round) {
        RoundEnding::EndedByRule
    } else if (state.units.values()).any(|u| u.round == round && u.phase == UnitPhase::Failed) {
        RoundEnding::Failed
    } else {
        RoundEnding::Completed
    }
}

/// Folds a `RoundEnded` of `round` into the round that ended and the failed rounds in a row; a
/// second one for the same round changes nothing.
pub fn fold_round_end(
    ended_round: &mut Option<u32>,
    failed_in_a_row: &mut u32,
    round: u32,
    ending: RoundEnding,
) {
    if *ended_round == Some(round) {
        return;
    }
    *ended_round = Some(round);
    *failed_in_a_row = match ending {
        RoundEnding::Failed => failed_in_a_row.saturating_add(1),
        RoundEnding::Completed | RoundEnding::EndedByRule | RoundEnding::Stopped => 0,
    };
}

/// A break rule that holds (ROUND-02B evaluates the rules; this is what it hands on).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleHit {
    /// Its place in the repeat's `rules`.
    pub index: u32,
    pub ends: RuleEnds,
    /// The rule's reason with its values filled in.
    pub reason: String,
}

/// What the driver knows after a step of a repeating session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StepFacts {
    /// The rule that holds, when one does.
    pub rule: Option<RuleHit>,
    /// The round has nothing left to run.
    pub round_over: bool,
    /// The session's time since it was created and its tokens so far (`round` is not read).
    pub usage: GuardUsage,
    /// The person asked to stop once this round is over.
    pub stop_after_asked: bool,
}

/// What the session does after a step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AfterStep {
    GoOn,
    /// The rest of the round is left out; the next round starts, or the session ends.
    EndRound {
        reason: Option<String>,
    },
    EndSession {
        status: SessionStatus,
        cause: StopCause,
        reason: String,
    },
}

/// After a step of round `round`: (1) a rule that ends the session; then, with the round over
/// also when a rule ends it, (2) the last round of "once" or "N rounds" is over: the session
/// completes (a rule that ended it still cuts its steps left); (3) a limit (time, then tokens, then the cap of "until stopped" once the
/// round is over); (4) a stop asked for after this round, once it is over; (5) a rule that ends
/// the round.
#[must_use]
pub fn after_step(plan: &RoundPlan, round: u32, facts: &StepFacts) -> AfterStep {
    let rule = facts.rule.as_ref();
    if let Some(hit) = rule.filter(|h| h.ends == RuleEnds::Session) {
        return AfterStep::EndSession {
            status: SessionStatus::Stopped,
            cause: StopCause::Rule { index: hit.index },
            reason: hit.reason.clone(),
        };
    }
    let over = facts.round_over || rule.is_some();
    let last = round >= plan.max_rounds.get();
    if over && last && plan.at_last == SessionStatus::Completed {
        return rule.map_or(AfterStep::GoOn, |hit| AfterStep::EndRound {
            reason: Some(hit.reason.clone()),
        });
    }
    let limits = SessionGuardLimits {
        max_duration_ms: plan.max_duration_ms,
        max_tokens: plan.max_tokens,
        ..SessionGuardLimits::default()
    };
    let usage = GuardUsage {
        round: 0,
        ..facts.usage
    };
    let cap = (over && last).then_some(LimitKind::Rounds);
    if let Some(kind) = guard_breach(&limits, usage).or(cap) {
        return AfterStep::EndSession {
            status: SessionStatus::StoppedAtLimit,
            cause: StopCause::Limit { kind },
            reason: limit_reason(kind, plan),
        };
    }
    if over && facts.stop_after_asked {
        return AfterStep::EndSession {
            status: SessionStatus::Stopped,
            cause: StopCause::User {
                when: StopWhen::AfterRound,
            },
            reason: "Stopped by you.".to_owned(),
        };
    }
    match rule {
        Some(hit) => AfterStep::EndRound {
            reason: Some(hit.reason.clone()),
        },
        None => AfterStep::GoOn,
    }
}

/// The sentence of a limit the session reached.
#[must_use]
pub fn limit_reason(kind: LimitKind, plan: &RoundPlan) -> String {
    match kind {
        LimitKind::Rounds => format!(
            "Limit of {} rounds reached.",
            grouped(u64::from(plan.max_rounds.get()))
        ),
        LimitKind::WallClock => format!(
            "Time limit of {} reached.",
            duration_text(plan.max_duration_ms.unwrap_or(0))
        ),
        LimitKind::TokenBudget => format!(
            "Limit of {} tokens reached.",
            grouped(plan.max_tokens.unwrap_or(0))
        ),
        LimitKind::Quota => "A plan limit of a CLI was reached.".to_owned(),
        LimitKind::Conversation => "A conversation has no messages left.".to_owned(),
        LimitKind::BilledCost => "The session's billed cost limit was reached.".to_owned(),
    }
}

/// The rounds to reduce to one line: those more than `keep` before `latest` that still hold
/// details, each once, oldest first. The round just before `latest` is always kept whole, even
/// with `keep` 1: a break rule reads `previous.*` from its checkpoints.
#[must_use]
pub fn plan_round_compaction(
    with_details: &[NonZeroU32],
    latest: u32,
    keep: NonZeroU32,
) -> Vec<NonZeroU32> {
    let keep = keep.get().max(2);
    let mut out: Vec<NonZeroU32> = (with_details.iter().copied())
        .filter(|r| r.get().saturating_add(keep) <= latest)
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// What a repeating session does when its round has nothing left to run, in the order of
/// [`after_step`]: after the last round it ends as the plan says; before it, it stops when the
/// person asked to after this round, else the next round starts.
pub(super) fn after_round(state: &SessionState, plan: &RoundPlan) -> EngineCommand {
    if state.round < plan.max_rounds.get() {
        if state.stop_after.is_some_and(|r| r <= state.round) {
            EngineCommand::EndSession {
                status: SessionStatus::Stopped,
            }
        } else {
            EngineCommand::StartRound {
                round: state.round.saturating_add(1),
            }
        }
    } else if plan.at_last == SessionStatus::Completed {
        EngineCommand::FinishSession
    } else {
        EngineCommand::EndSession {
            status: plan.at_last,
        }
    }
}

/// With "go on", a failed step ends its round and the session moves on as after any round,
/// unless this is the [`FAILED_ROUNDS_IN_A_ROW_MAX`]th failed round in a row: then it holds.
pub(super) fn go_on_after_failure(state: &SessionState) -> Option<EngineCommand> {
    let plan = state.repeating()?;
    let again = state.failed_in_a_row.saturating_add(1) < FAILED_ROUNDS_IN_A_ROW_MAX;
    (plan.on_failed == OnFailedStep::GoOn && again).then(|| after_round(state, plan))
}

/// `1234567` as `1,234,567`.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && digits.len().saturating_sub(i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `5_400_000` ms as `1 hour 30 minutes`.
fn duration_text(ms: u64) -> String {
    let secs = ms / 1000;
    let parts = [
        (secs / 3600, "hour"),
        (secs % 3600 / 60, "minute"),
        (secs % 60, "second"),
    ];
    let text: Vec<String> = (parts.iter())
        .filter(|(n, _)| *n > 0)
        .map(|(n, unit)| format!("{n} {unit}{}", if *n == 1 { "" } else { "s" }))
        .collect();
    if text.is_empty() {
        "0 seconds".to_owned()
    } else {
        text.join(" ")
    }
}

#[cfg(test)]
mod tests {
    use flow_contracts::{
        OutputKind, OutputValidationRecord, SessionEvent, TurnId, session_runtime::Actor,
    };
    use serde_json::{Value, json};

    use super::super::{
        decide::{
            EngineCommand as C, HoldReason, decide,
            tests::{Res, key, pass, run, turn},
        },
        restore::logged_rounds,
        state::{EngineEvent as E, PlannedTurn, UnitKey, apply},
    };
    use super::*;

    fn plan(raw: Value) -> Res<RoundPlan> {
        let repeat: FlowRepeat = serde_json::from_value(raw).map_err(|e| e.to_string())?;
        Ok(round_plan(&repeat))
    }

    fn session(ids: &[&str], repeat: Option<Value>) -> Res<SessionState> {
        let turns = (1u32..).zip(ids).map(|(order, id)| {
            let kind = if *id == "plan" {
                json!({ "output_kind": "Cards" })
            } else {
                json!({})
            };
            turn(id, order, kind)
        });
        let turns: Vec<PlannedTurn> = turns.collect::<Res<_>>()?;
        let mut s = SessionState::new(turns, NonZeroU32::MIN);
        s.repeat = repeat.map(plan).transpose()?;
        Ok(s)
    }

    /// Runs one attempt of a whole step: it passes and completes, or fails for good.
    fn step(s: SessionState, k: &UnitKey, ok: bool) -> Res<SessionState> {
        if ok {
            let done = E::TurnCompleted {
                turn_id: k.turn_id.clone(),
            };
            return run(pass(s, k)?, &[done]);
        }
        let record = OutputValidationRecord {
            expected_kind: OutputKind::Text,
            delivered_kind: None,
            passed: false,
            errors: Vec::new(),
            attempt: NonZeroU32::MIN.saturating_add(1),
        };
        let (key, started) = (k.clone(), E::TurnStarted { key: k.clone() });
        run(
            s,
            &[
                started,
                E::RunFinished { key: key.clone() },
                E::OutputChecked { key, record },
            ],
        )
    }

    #[test]
    fn a_flow_that_repeats_runs_every_step_again_in_each_round_then_ends() -> Res<()> {
        let stopped = C::EndSession {
            status: SessionStatus::StoppedAtLimit,
        };
        for (repeat, rounds, end) in [
            (
                Some(json!({ "mode": { "kind": "rounds", "count": 3 } })),
                3,
                C::FinishSession,
            ),
            (
                Some(json!({ "mode": { "kind": "until_stopped", "max_rounds": 3 } })),
                3,
                stopped,
            ),
            (None, 1, C::FinishSession),
        ] {
            let mut s = session(&["plan", "build", "check"], repeat)?;
            for round in 1..=rounds {
                assert_eq!(decide(&s), [C::StartRound { round }]);
                s = run(s, &[E::RoundStarted { round }])?;
                for id in ["plan", "build", "check"] {
                    let k = key(id, None, round)?;
                    let start = C::StartTurn {
                        key: k.clone(),
                        step_id: id.into(),
                        round,
                    };
                    assert_eq!(decide(&s), [start], "{id} in round {round}");
                    s = step(s, &k, true)?;
                }
            }
            assert_eq!(decide(&s), [end]);
        }
        Ok(())
    }

    #[test]
    fn go_on_moves_past_a_failed_round_until_three_in_a_row() -> Res<()> {
        let failed = C::Hold {
            turn_id: Some(TurnId::new("trn_build")),
            reason: HoldReason::Failed,
        };
        let rounds = |n: u32, on: &str| json!({ "mode": { "kind": "rounds", "count": n }, "on_failed_step": on });
        for (repeat, outcomes, last) in [
            (
                Some(rounds(3, "go_on")),
                &[false, true, false][..],
                C::FinishSession,
            ),
            (
                Some(rounds(5, "go_on")),
                &[false, false, false],
                failed.clone(),
            ),
            (Some(rounds(5, "wait_for_me")), &[false], failed.clone()),
            (
                Some(json!({ "mode": { "kind": "rounds", "count": 5 } })),
                &[false],
                failed.clone(),
            ),
            (None, &[false], failed),
        ] {
            let mut s = run(
                session(&["build"], repeat)?,
                &[E::RoundStarted { round: 1 }],
            )?;
            for (round, ok) in (1u32..).zip(outcomes) {
                s = step(s, &key("build", None, round)?, *ok)?;
                let ending = round_ending(&s, round);
                assert_eq!(
                    ending,
                    if *ok {
                        RoundEnding::Completed
                    } else {
                        RoundEnding::Failed
                    }
                );
                if round == u32::try_from(outcomes.len()).map_err(|e| e.to_string())? {
                    assert_eq!(decide(&s), std::slice::from_ref(&last));
                    continue;
                }
                assert_eq!(decide(&s), [C::StartRound { round: round + 1 }]);
                let next = E::RoundStarted { round: round + 1 };
                s = run(s, &[E::RoundEnded { round, ending }, next])?;
            }
        }
        Ok(())
    }

    #[test]
    fn an_ended_round_skips_its_other_steps_and_a_stop_waits_for_the_round() -> Res<()> {
        let s = session(
            &["a", "b"],
            Some(json!({ "mode": { "kind": "rounds", "count": 3 } })),
        )?;
        let s = step(
            run(s, &[E::RoundStarted { round: 1 }])?,
            &key("a", None, 1)?,
            true,
        )?;
        let ended = |round| E::RoundEnded {
            round,
            ending: RoundEnding::EndedByRule,
        };
        let s = run(s, &[ended(1)])?;
        assert_eq!(round_ending(&s, 1), RoundEnding::EndedByRule);
        assert_eq!(decide(&s), [C::StartRound { round: 2 }]);
        assert!(
            apply(s.clone(), &ended(2)).is_err(),
            "not the current round"
        );
        let s = run(s, &[E::RoundStarted { round: 2 }])?;
        assert_eq!(
            decide(&run(s.clone(), &[ended(2)])?),
            [C::StartRound { round: 3 }]
        );
        let s = run(s, &[E::StopAsked { round: 2 }])?;
        let a = key("a", None, 2)?;
        let start = C::StartTurn {
            key: a.clone(),
            step_id: "a".into(),
            round: 2,
        };
        assert_eq!(decide(&s), [start], "the round goes on");
        let s = step(step(s, &a, true)?, &key("b", None, 2)?, true)?;
        assert_eq!(
            decide(&s),
            [C::EndSession {
                status: SessionStatus::Stopped
            }]
        );
        Ok(())
    }

    #[test]
    fn a_rule_that_ends_the_last_round_skips_its_steps_left_and_completes() -> Res<()> {
        let rule = StepFacts {
            rule: Some(RuleHit {
                index: 0,
                ends: RuleEnds::Round,
                reason: "Done early.".into(),
            }),
            stop_after_asked: true,
            ..StepFacts::default()
        };
        let cut = AfterStep::EndRound {
            reason: Some("Done early.".into()),
        };
        for (repeat, rounds) in [
            (json!({ "mode": { "kind": "rounds", "count": 2 } }), 2),
            (json!({ "mode": { "kind": "once" } }), 1),
        ] {
            let mut s = session(&["a", "b"], Some(repeat))?;
            for round in 1..rounds {
                s = run(s, &[E::RoundStarted { round }])?;
                s = step(
                    step(s, &key("a", None, round)?, true)?,
                    &key("b", None, round)?,
                    true,
                )?;
            }
            s = run(
                s,
                &[
                    E::RoundStarted { round: rounds },
                    E::StopAsked { round: rounds },
                ],
            )?;
            s = step(s, &key("a", None, rounds)?, true)?;
            let plan = s.repeat.ok_or("a plan")?;
            assert_eq!(after_step(&plan, rounds, &rule), cut);
            let ending = RoundEnding::EndedByRule;
            s = run(
                s,
                &[E::RoundEnded {
                    round: rounds,
                    ending,
                }],
            )?;
            assert_eq!(decide(&s), [C::FinishSession], "b is left out");
        }
        Ok(())
    }

    #[test]
    fn after_step_keeps_the_order_of_rule_last_round_limit_stop_and_round_rule() -> Res<()> {
        let until = plan(
            json!({ "mode": { "kind": "until_stopped", "max_rounds": 20 },
            "max_duration_ms": 3_600_000, "max_tokens": 200_000 }),
        )?;
        let last = plan(json!({ "mode": { "kind": "rounds", "count": 3 }, "max_tokens": 10 }))?;
        let hit = |ends| {
            Some(RuleHit {
                index: 1,
                ends,
                reason: "Rejected.".into(),
            })
        };
        let facts = |rule, round_over, tokens, elapsed_ms, stop_after_asked| StepFacts {
            rule,
            round_over,
            usage: GuardUsage {
                round: 0,
                tokens,
                elapsed_ms,
            },
            stop_after_asked,
        };
        let end = |status, cause, reason: &str| AfterStep::EndSession {
            status,
            cause,
            reason: reason.into(),
        };
        let limit = |kind, reason| {
            end(
                SessionStatus::StoppedAtLimit,
                StopCause::Limit { kind },
                reason,
            )
        };
        let by_you = StopCause::User {
            when: StopWhen::AfterRound,
        };
        let stopped = end(SessionStatus::Stopped, by_you, "Stopped by you.");
        let rule = end(
            SessionStatus::Stopped,
            StopCause::Rule { index: 1 },
            "Rejected.",
        );
        for (plan, round, facts, want) in [
            (
                until,
                20,
                facts(hit(RuleEnds::Session), true, 500_000, 4_000_000, true),
                rule,
            ),
            (
                last,
                3,
                facts(hit(RuleEnds::Round), false, 50, 0, true),
                AfterStep::EndRound {
                    reason: Some("Rejected.".into()),
                },
            ),
            (last, 3, facts(None, true, 50, 0, true), AfterStep::GoOn),
            (
                until,
                2,
                facts(None, false, 300_000, 3_600_000, true),
                limit(LimitKind::WallClock, "Time limit of 1 hour reached."),
            ),
            (
                until,
                2,
                facts(None, false, 200_000, 0, false),
                limit(LimitKind::TokenBudget, "Limit of 200,000 tokens reached."),
            ),
            (
                until,
                20,
                facts(None, true, 0, 0, true),
                limit(LimitKind::Rounds, "Limit of 20 rounds reached."),
            ),
            (until, 20, facts(None, false, 0, 0, false), AfterStep::GoOn),
            (until, 2, facts(None, true, 0, 0, true), stopped.clone()),
            (until, 2, facts(None, false, 0, 0, true), AfterStep::GoOn),
            (
                until,
                2,
                facts(hit(RuleEnds::Round), false, 0, 0, true),
                stopped,
            ),
            (
                until,
                2,
                facts(hit(RuleEnds::Round), false, 0, 0, false),
                AfterStep::EndRound {
                    reason: Some("Rejected.".into()),
                },
            ),
            (until, 2, StepFacts::default(), AfterStep::GoOn),
        ] {
            assert_eq!(after_step(&plan, round, &facts), want, "{facts:?}");
        }
        Ok(())
    }

    #[test]
    fn plans_resolution_and_problems_follow_the_shared_cases() -> Res<()> {
        let cases: Value =
            serde_json::from_str(include_str!("../../../../tests/fixtures/repeat-cases.json"))
                .map_err(|e| e.to_string())?;
        let repeat =
            |v: &Value| serde_json::from_value::<FlowRepeat>(v.clone()).map_err(|e| e.to_string());
        let list = |k: &str| cases[k].as_array().cloned().ok_or_else(|| k.to_owned());
        for case in list("plan")? {
            let p = round_plan(&repeat(&case["repeat"])?);
            let got = json!({ "max_rounds": p.max_rounds, "at_last": p.at_last, "delay_ms": p.delay_ms,
                "on_failed": p.on_failed, "max_duration_ms": p.max_duration_ms, "max_tokens": p.max_tokens });
            for k in [
                "max_rounds",
                "at_last",
                "delay_ms",
                "on_failed",
                "max_duration_ms",
                "max_tokens",
            ] {
                assert_eq!(got[k], case[k], "{k} of {}", case["repeat"]);
            }
        }
        for case in list("resolve")? {
            let side = |k: &str| {
                serde_json::from_value::<Option<FlowRepeat>>(case[k].clone())
                    .map_err(|e| e.to_string())
            };
            let (flow, start, want) = (side("flow")?, side("start")?, side("resolved")?);
            assert_eq!(
                resolved_repeat(flow.as_ref(), start.as_ref()),
                want.as_ref()
            );
        }
        for case in list("problems")? {
            let r = repeat(&case["repeat"])?;
            let problems = repeat_problems(&r, case["has_per_card_step"].as_bool() == Some(true));
            let got: Vec<Value> = (problems.iter())
                .map(|p| {
                    assert_eq!(json!(repeat_problem_text(p)), cases["sentences"][p.code()]);
                    if let RepeatProblem::LimitZero(field) = p {
                        json!({ "code": p.code(), "field": field })
                    } else {
                        json!({ "code": p.code() })
                    }
                })
                .collect();
            assert_eq!(json!(got), case["problems"], "{}", case["repeat"]);
            assert!(repeat_problems(&r, true).contains(&RepeatProblem::WithCards));
        }
        let once = repeat(&json!({ "mode": { "kind": "once" } }))?;
        assert_eq!(round_plan(&once).max_rounds, NonZeroU32::MIN);
        Ok(())
    }

    #[test]
    fn logged_rounds_fold_round_ends_and_stops() {
        let ended = |round, ending| SessionEvent::RoundEnded {
            round,
            ending,
            reason: None,
        };
        let stop = SessionEvent::StopAsked {
            when: StopWhen::AfterRound,
            round: 2,
            by: Actor::User,
        };
        let log = [
            SessionEvent::RoundStarted { round: 1 },
            ended(1, RoundEnding::Failed),
            SessionEvent::RoundStarted { round: 2 },
            ended(2, RoundEnding::Failed),
            ended(2, RoundEnding::Failed),
            stop,
        ];
        let logged = logged_rounds(&log);
        let got = (
            logged.round,
            logged.ended_round,
            logged.failed_in_a_row,
            logged.stop_after,
        );
        assert_eq!(got, (2, Some(2), 2, Some(2)), "a round ends once");
        let more = [
            SessionEvent::RoundStarted { round: 3 },
            ended(3, RoundEnding::Completed),
        ];
        let logged = logged_rounds(log.iter().chain(&more));
        assert_eq!((logged.ended_round, logged.failed_in_a_row), (Some(3), 0));
    }

    #[test]
    fn compaction_names_each_round_older_than_the_kept_ones_once() -> Res<()> {
        let n = |r: u32| NonZeroU32::new(r).ok_or("round 0");
        let keep = n(200)?;
        let upto = |a: u32, b: u32| (a..=b).filter_map(NonZeroU32::new).collect::<Vec<_>>();
        assert!(plan_round_compaction(&upto(1, 200), 200, keep).is_empty());
        let mut with = upto(1, 201);
        with.push(n(1)?);
        assert_eq!(plan_round_compaction(&with, 201, keep), [n(1)?]);
        assert_eq!(plan_round_compaction(&upto(2, 202), 202, keep), [n(2)?]);
        // With one round kept, the round before the new one still keeps what `previous.*` reads.
        assert_eq!(plan_round_compaction(&upto(1, 3), 3, n(1)?), [n(1)?]);
        assert!(plan_round_compaction(&upto(1, 2), 2, n(1)?).is_empty());
        Ok(())
    }
}
