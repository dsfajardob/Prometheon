//! Steps outside the card rounds (MIXED-01): a step of a flow that works card by card may say
//! it runs once before the cards, or after the rounds (after each round, or once when the
//! session ends), and what such an after step is told of the work before it.
//!
//! Types and bounds only. Where a marked step may stand, the order a session runs it in and how
//! the round report is built are pure functions of `flow-engine`.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::FlowTurnDef;

/// The most Done cards a round report lists; it counts the others in `left_out`.
pub const ROUND_REPORT_MAX_CARDS: usize = 50;
/// The most changed file paths a round report lists for one card.
pub const ROUND_REPORT_MAX_FILES_PER_CARD: usize = 30;
/// The most characters of one card's summary in a round report.
pub const ROUND_REPORT_SUMMARY_MAX_CHARS: usize = 280;
/// The most bytes of a round report once written into a prompt.
pub const ROUND_REPORT_MAX_BYTES: usize = 32 * 1024;

/// Where a step stands against the card rounds (`FlowTurnDef::segment`). `None` on the step
/// means `Main`. Only a step of a flow with a step that works card by card may be marked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum StepSegment {
    /// Runs once, in the first round, ahead of every step of the rounds.
    Before,
    /// Runs with the rounds, as every step does.
    #[default]
    Main,
    /// Runs after the rounds, when its `AfterCadence` says.
    After,
}

/// When an `After` step runs (`FlowTurnDef::after_cadence`). `None` on the step means
/// `EachRound`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum AfterCadence {
    /// At the end of each round in which a card went Done, once the round was delivered.
    #[default]
    EachRound,
    /// Once, when the session is about to finish as completed.
    SessionEnd,
}

/// What an `After` step is told of the work before it: the Done cards and the deliveries.
/// Its texts were written by agents and people: a prompt holds them as data, never a CLI option.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RoundReport {
    /// The round reported on (`EachRound`); `None` means the whole session (`SessionEnd`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope_round: Option<u32>,
    /// At most [`ROUND_REPORT_MAX_CARDS`].
    pub cards: Vec<RoundCardReport>,
    pub deliveries: Vec<RoundDeliveryReport>,
    /// How many Done cards the list leaves out.
    pub left_out: u32,
}

/// One Done card of a round report.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RoundCardReport {
    pub code: String,
    pub title: String,
    /// The round the card went Done in.
    pub round: u32,
    /// The card's latest output summary, at most [`ROUND_REPORT_SUMMARY_MAX_CHARS`] characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// The files the card changed, relative to its folder; at most
    /// [`ROUND_REPORT_MAX_FILES_PER_CARD`].
    pub files: Vec<String>,
}

/// One delivery of a round report that was not taken back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RoundDeliveryReport {
    /// The linked folder delivered to (`DeliveryRecord::folder_id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_id: Option<String>,
    pub target_branch: String,
    /// The commit the target branch was moved to.
    pub delivered_head: String,
}

impl FlowTurnDef {
    /// Where this step stands against the card rounds: `segment`, else `Main`.
    #[must_use]
    pub fn effective_segment(&self) -> StepSegment {
        self.segment.unwrap_or_default()
    }

    /// When this step runs after the rounds: its `after_cadence`, else `EachRound`, for an
    /// `After` step; `None` for any other step, whatever `after_cadence` says.
    #[must_use]
    pub fn effective_after_cadence(&self) -> Option<AfterCadence> {
        match self.effective_segment() {
            StepSegment::After => Some(self.after_cadence.unwrap_or_default()),
            StepSegment::Before | StepSegment::Main => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// `tests/fixtures/mixed-flow-cases.json`: the cases `flow-engine` and its TypeScript twin
    /// both run. Here, its bounds are these constants, what it says parses parses, keeps its
    /// shape (an unset mark stays out of the JSON) and has the effective mark it names, and
    /// what it says is refused does not parse.
    #[test]
    fn the_shared_mixed_cases_hold_the_wire_shape_and_the_bounds() -> TestResult {
        let cases: Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/mixed-flow-cases.json"
        ))?;
        for (key, want) in [
            ("round_report_max_cards", ROUND_REPORT_MAX_CARDS),
            (
                "round_report_max_files_per_card",
                ROUND_REPORT_MAX_FILES_PER_CARD,
            ),
            (
                "round_report_summary_max_chars",
                ROUND_REPORT_SUMMARY_MAX_CHARS,
            ),
            ("round_report_max_bytes", ROUND_REPORT_MAX_BYTES),
        ] {
            assert_eq!(cases["bounds"][key], json!(want), "{key}");
        }
        let mut refused = 0;
        for case in cases["parse"].as_array().ok_or("parse")? {
            let parsed = serde_json::from_value::<FlowTurnDef>(case["turn"].clone());
            match (parsed, case["ok"].as_bool()) {
                (Ok(turn), Some(true)) => {
                    assert_eq!(serde_json::to_value(&turn)?, case["turn"]);
                    assert_eq!(json!(turn.effective_segment()), case["effective_segment"]);
                    let cadence = json!(turn.effective_after_cadence());
                    assert_eq!(cadence, case["effective_after_cadence"], "{case}");
                }
                (Err(_), Some(false)) => refused += 1,
                (parsed, ok) => return Err(format!("{case}: {parsed:?}, ok {ok:?}").into()),
            }
        }
        assert!(refused >= 4, "refused cases");
        for case in cases["problems"].as_array().ok_or("problems")? {
            serde_json::from_value::<Vec<FlowTurnDef>>(case["turns"].clone())?;
        }
        Ok(())
    }

    #[test]
    fn a_round_report_keeps_its_wire_shape() -> TestResult {
        let raw = json!({"scope_round": 2, "cards": [{"code": "C-1", "title": "Login",
            "round": 2, "summary": "Adds the form.", "files": ["src/login.ts"]}],
            "deliveries": [{"folder_id": "app", "target_branch": "main",
            "delivered_head": "abc123"}], "left_out": 0});
        let report: RoundReport = serde_json::from_value(raw.clone())?;
        assert_eq!(serde_json::to_value(&report)?, raw);
        let whole = json!({"cards": [], "deliveries": [], "left_out": 3});
        let report: RoundReport = serde_json::from_value(whole.clone())?;
        assert_eq!(
            (report.scope_round, serde_json::to_value(&report)?),
            (None, whole)
        );
        Ok(())
    }
}
