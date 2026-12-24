//! Repeating rounds (ROUND-01): how a flow file says it runs its steps again, and what a session
//! keeps about its rounds and about why it stopped.
//!
//! "Round" here is the session's round (`Session::current_round`), never a `Loop` iteration
//! inside a step nor a named group of steps (`FlowRoundDef`). Every count is a `NonZeroU32` with
//! a highest value, so a session that repeats always has a cap.
//!
//! Types and bounds only. Which repeat a session runs, its plan of rounds and the checks of a
//! flow's repeat are pure functions of `flow-engine`.

use std::num::NonZeroU32;

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{LimitKind, TokenUsage, TurnId};

/// The highest number of rounds a flow file or a start may hold.
pub const REPEAT_MAX_ROUNDS: u32 = 10_000;
/// The number of rounds "until stopped" starts with in a form.
pub const REPEAT_DEFAULT_MAX_ROUNDS: u32 = 100;
/// The longest wait between two rounds: 24 hours.
pub const REPEAT_MAX_DELAY_SECS: u32 = 86_400;
/// The most break rules one flow holds.
pub const BREAK_RULES_MAX: usize = 20;
/// The most characters of a break rule's reason, as written.
pub const BREAK_RULE_REASON_MAX_CHARS: usize = 200;
/// The most characters of the sentence a stop keeps and shows.
pub const STOP_REASON_MAX_CHARS: usize = 500;
/// Failed rounds in a row after which a session that goes on after a failed step waits for the
/// person.
pub const FAILED_ROUNDS_IN_A_ROW_MAX: u32 = 3;
/// How many rounds keep their details when the settings do not say (`AppSettings::kept_rounds`).
pub const DEFAULT_KEPT_ROUNDS: u32 = 200;
/// How many rounds of turn items the session itself keeps.
pub const SESSION_ITEMS_KEPT_ROUNDS: u32 = 20;

/// How often a session runs its flow's steps. A flow without `repeat` runs once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RepeatMode {
    Once,
    /// Exactly `count` rounds; the session is `Completed` after the last.
    Rounds {
        count: NonZeroU32,
    },
    /// Until a rule or the person stops it, and never past `max_rounds`: at the cap the session
    /// ends `StoppedAtLimit`. There is no "until stopped" without a number.
    UntilStopped {
        max_rounds: NonZeroU32,
    },
}

/// What a session that repeats does when a step of a round fails.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum OnFailedStep {
    /// The failed step waits for the person, as in a session that does not repeat.
    #[default]
    WaitForMe,
    /// The round ends and the next one starts, until [`FAILED_ROUNDS_IN_A_ROW_MAX`] rounds in a
    /// row failed.
    GoOn,
}

/// What a break rule ends when its condition holds. A rule never starts or adds a round.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum RuleEnds {
    Round,
    Session,
}

/// A condition over names of the flow context (`risk.verdict == "fail"`) checked after each
/// step. `reason` may quote a value: `Rejected: {risk.findings}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BreakRule {
    pub when: String,
    pub ends: RuleEnds,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// How a flow repeats its steps: a key of the flow file and of its graph, and of a start that
/// replaces it for one session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FlowRepeat {
    pub mode: RepeatMode,
    /// Seconds between the end of a round and the start of the next; missing or 0: no wait.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay_secs: Option<u32>,
    /// Missing means [`OnFailedStep::WaitForMe`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_failed_step: Option<OnFailedStep>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules: Option<Vec<BreakRule>>,
    /// Milliseconds since the session was created, pauses included; missing means no limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub max_duration_ms: Option<u64>,
    /// Input and output tokens of every step so far; missing means no limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub max_tokens: Option<u64>,
}

/// How one round ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum RoundEnding {
    Completed,
    EndedByRule,
    Failed,
    Stopped,
}

/// When the person's Stop takes effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum StopWhen {
    AfterRound,
    Now,
}

/// Who or what stopped a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "cause", rename_all = "snake_case")]
pub enum StopCause {
    /// The break rule at `index` of the repeat in force ended the session.
    Rule {
        index: u32,
    },
    Limit {
        kind: LimitKind,
    },
    User {
        when: StopWhen,
    },
    /// "Stop here" at a gate.
    Gate,
}

/// Why and where a session stopped. Set with `Stopped` and `StoppedAtLimit`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionStop {
    pub cause: StopCause,
    pub round: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<TurnId>,
    /// The sentence shown, at most [`STOP_REASON_MAX_CHARS`] characters.
    pub reason: String,
    #[specta(type = specta_typescript::Number)]
    pub at_utc_ms: i64,
}

/// What changes while a session repeats.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionRepeatState {
    /// When the next round starts, while the session waits between two rounds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub next_round_at_utc_ms: Option<i64>,
    /// The person asked to stop once this round is over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_after_round: Option<NonZeroU32>,
}

/// The one line kept for a round whose details were removed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RoundSummary {
    pub outputs: u32,
    #[specta(type = specta_typescript::Number)]
    pub output_bytes: u64,
}

/// One round of a session, as the workspace store keeps it (`session_rounds`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionRoundRecord {
    pub number: NonZeroU32,
    #[specta(type = specta_typescript::Number)]
    pub started_at_utc_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub ended_at_utc_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ending: Option<RoundEnding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub tokens: TokenUsage,
    /// Set once the round's details were removed: what is left of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<RoundSummary>,
}

/// The answer to `GET /api/sessions/{id}/rounds`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionRoundsResponse {
    pub rounds: Vec<SessionRoundRecord>,
    /// How many rounds keep their details.
    pub kept_rounds: NonZeroU32,
}

/// The body of `POST /api/sessions/{id}/rounds/stop`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct StopRoundsRequest {
    pub when: StopWhen,
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// `tests/fixtures/repeat-cases.json`: the cases the rules of `flow-engine` and their
    /// TypeScript twin both run. Here, its bounds are these constants, what it says parses
    /// parses and keeps its shape, and what it says is refused does not parse.
    #[test]
    fn the_shared_repeat_cases_hold_the_wire_shape_and_the_bounds() -> TestResult {
        let cases: Value =
            serde_json::from_str(include_str!("../../../tests/fixtures/repeat-cases.json"))?;
        let bounds = &cases["bounds"];
        for (key, want) in [
            ("max_rounds", REPEAT_MAX_ROUNDS),
            ("default_max_rounds", REPEAT_DEFAULT_MAX_ROUNDS),
            ("max_delay_secs", REPEAT_MAX_DELAY_SECS),
            ("failed_rounds_in_a_row_max", FAILED_ROUNDS_IN_A_ROW_MAX),
            ("default_kept_rounds", DEFAULT_KEPT_ROUNDS),
            ("session_items_kept_rounds", SESSION_ITEMS_KEPT_ROUNDS),
        ] {
            assert_eq!(bounds[key], json!(want), "{key}");
        }
        for (key, want) in [
            ("break_rules_max", BREAK_RULES_MAX),
            ("break_rule_reason_max_chars", BREAK_RULE_REASON_MAX_CHARS),
            ("stop_reason_max_chars", STOP_REASON_MAX_CHARS),
        ] {
            assert_eq!(bounds[key], json!(want), "{key}");
        }

        let mut modes = [false; 3];
        for case in cases["parse"].as_array().ok_or("parse")? {
            let parsed = serde_json::from_value::<FlowRepeat>(case["repeat"].clone());
            match (parsed, case["ok"].as_bool()) {
                (Ok(repeat), Some(true)) => {
                    assert_eq!(serde_json::to_value(&repeat)?, case["repeat"]);
                    match repeat.mode {
                        RepeatMode::Once => modes[0] = true,
                        RepeatMode::Rounds { .. } => modes[1] = true,
                        RepeatMode::UntilStopped { .. } => modes[2] = true,
                    }
                }
                (Err(_), Some(false)) => {}
                (parsed, ok) => return Err(format!("{case}: {parsed:?}, ok {ok:?}").into()),
            }
        }
        assert_eq!(modes, [true; 3], "a case for every mode");

        let checked = (cases["problems"].as_array().ok_or("problems")?.iter())
            .chain(cases["plan"].as_array().ok_or("plan")?);
        for case in checked {
            serde_json::from_value::<FlowRepeat>(case["repeat"].clone())?;
        }
        for case in cases["resolve"].as_array().ok_or("resolve")? {
            for side in ["flow", "start", "resolved"] {
                serde_json::from_value::<Option<FlowRepeat>>(case[side].clone())?;
            }
        }
        Ok(())
    }

    #[test]
    fn a_stop_and_a_round_record_keep_their_wire_shape() -> TestResult {
        for raw in [
            json!({"cause": {"cause": "rule", "index": 1}, "round": 3, "turn_id": "trn_risk",
                "reason": "Nothing left to sell.", "at_utc_ms": 5}),
            json!({"cause": {"cause": "limit", "kind": "rounds"}, "round": 20,
                "reason": "Limit of 20 rounds reached.", "at_utc_ms": 6}),
            json!({"cause": {"cause": "user", "when": "after_round"}, "round": 2,
                "reason": "Stopped by you.", "at_utc_ms": 7}),
            json!({"cause": {"cause": "gate"}, "round": 1, "reason": "Stopped at 'Risk'.",
                "at_utc_ms": 8}),
        ] {
            let stop: SessionStop = serde_json::from_value(raw.clone())?;
            assert_eq!(serde_json::to_value(stop)?, raw);
        }
        let record = json!({"number": 4, "started_at_utc_ms": 1, "ended_at_utc_ms": 2,
            "ending": "ended_by_rule", "reason": "Rejected: too risky",
            "tokens": {"input_tokens": 10, "output_tokens": 3},
            "summary": {"outputs": 2, "output_bytes": 512}});
        let parsed: SessionRoundRecord = serde_json::from_value(record.clone())?;
        assert_eq!(serde_json::to_value(parsed)?, record);
        let mut zero = record;
        zero["number"] = json!(0);
        assert!(serde_json::from_value::<SessionRoundRecord>(zero).is_err());
        Ok(())
    }
}
