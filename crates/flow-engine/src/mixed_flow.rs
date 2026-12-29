//! Where a step marked before or after the card rounds may stand (MIXED-01B). Pure: the
//! problems of a flow's steps, each naming its step, read by `flow_validation::check_turns`.
//!
//! A step works card by card when its `step_mode` is `PerCardLoop`; it plans the cards when its
//! `output_kind` is `Cards`. Steps run by `order_index`, then as listed, and must stand
//! `Before* → Main+ → After*`, with every after-each-round step ahead of every session-end one.

use flow_contracts::{
    AfterCadence, FlowTurnDef, OutputKind, StepMode, StepSegment, ValidationDiagnostic,
    ValidationSeverity,
};

/// The step plans the cards or works card by card.
fn is_card_step(step: &FlowTurnDef) -> bool {
    step.output_kind == Some(OutputKind::Cards) || step.step_mode == Some(StepMode::PerCardLoop)
}

/// Where the step stands for the order rules: a card step stands with the rounds, whatever its
/// mark says (that mark is refused on its own).
fn place(step: &FlowTurnDef) -> StepSegment {
    if is_card_step(step) {
        StepSegment::Main
    } else {
        step.effective_segment()
    }
}

fn at_session_end(step: &FlowTurnDef) -> bool {
    place(step) == StepSegment::After
        && step.effective_after_cadence() == Some(AfterCadence::SessionEnd)
}

/// Every rule of the before and after marks that the steps break, in step order and, for one
/// step, in the order of `tests/fixtures/mixed-flow-cases.json`. A step with no mark, or marked
/// `Main`, breaks none of them, except for an `after_cadence` it should not have (a warning).
#[must_use]
pub fn mixed_step_problems(steps: &[FlowTurnDef]) -> Vec<ValidationDiagnostic> {
    let mut order: Vec<&FlowTurnDef> = steps.iter().collect();
    order.sort_by_key(|s| s.order_index);
    let cards = order
        .iter()
        .any(|s| s.step_mode == Some(StepMode::PerCardLoop));
    let mut found = Vec::new();
    for (i, step) in order.iter().enumerate() {
        let ahead = order.get(..i).unwrap_or_default();
        let behind = order.get(i + 1..).unwrap_or_default();
        let marked = step.effective_segment() != StepSegment::Main;
        let name = step.title.trim();
        let mut report = |severity, code: &str, message: String| {
            found.push(ValidationDiagnostic {
                severity,
                code: code.to_owned(),
                message,
                node_id: None,
                edge_id: None,
                turn_id: Some(step.id.clone()),
                loop_id: None,
            });
        };
        let error = ValidationSeverity::Error;
        if marked && !cards {
            let message = format!(
                "Step '{name}' is marked before or after, but this flow has no step that works card by card."
            );
            report(error, "segment_without_cards", message);
            continue;
        }
        if marked && is_card_step(step) {
            let message = format!(
                "Step '{name}' plans cards or works card by card: it cannot be marked before or after."
            );
            report(error, "segment_on_card_step", message);
            continue;
        }
        let misplaced = match place(step) {
            StepSegment::Before => (ahead.iter().any(|s| place(s) != StepSegment::Before)).then(|| {
                let message = format!(
                    "Step '{name}' is marked before: only steps marked before may come ahead of it."
                );
                ("segment_before_misplaced", message)
            }),
            StepSegment::After if behind.iter().any(|s| place(s) != StepSegment::After) => {
                let message =
                    format!("Step '{name}' is marked after: only steps marked after may follow it.");
                Some(("segment_after_misplaced", message))
            }
            StepSegment::After => (!at_session_end(step) && ahead.iter().any(|s| at_session_end(s)))
                .then(|| {
                    let message = format!(
                        "Step '{name}' runs after each round: it must come before every step that runs at session end."
                    );
                    ("segment_after_misplaced", message)
                }),
            StepSegment::Main => None,
        };
        if let Some((code, message)) = misplaced {
            report(error, code, message);
        }
        if marked && step.skippable_when.is_some() {
            let message = format!(
                "Step '{name}' is marked before or after: it cannot also be left out at launch."
            );
            report(error, "segment_skippable", message);
        }
        if step.after_cadence.is_some() && step.effective_segment() != StepSegment::After {
            let message = format!(
                "Step '{name}' says when it runs after the rounds, but it is not marked after."
            );
            report(
                ValidationSeverity::Warning,
                "after_cadence_without_after",
                message,
            );
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use flow_contracts::FlowConfigFile;
    use serde_json::{Value, json};

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn cases() -> Result<Vec<Value>, Box<dyn std::error::Error>> {
        let cases: Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/mixed-flow-cases.json"
        ))?;
        Ok(cases["problems"].as_array().ok_or("problems")?.clone())
    }

    fn shown(found: &[ValidationDiagnostic]) -> Result<Value, serde_json::Error> {
        let rows: Vec<Value> = (found.iter())
            .map(|d| {
                let turn_id = d.turn_id.as_ref().map(flow_contracts::StepId::as_str);
                let severity = serde_json::to_value(d.severity)?;
                Ok(
                    json!({"turn_id": turn_id, "code": d.code, "severity": severity,
                    "message": d.message}),
                )
            })
            .collect::<Result<_, serde_json::Error>>()?;
        Ok(Value::Array(rows))
    }

    /// Every case of the shared fixture: its codes, severities, step ids and sentences, in its
    /// order.
    #[test]
    fn mixed_step_problems_match_the_shared_cases() -> TestResult {
        let cases = cases()?;
        for case in &cases {
            let steps: Vec<FlowTurnDef> = serde_json::from_value(case["turns"].clone())?;
            let got = shown(&mixed_step_problems(&steps))?;
            assert_eq!(got, case["problems"], "{}", case["name"]);
        }
        let codes: Vec<&str> = (cases.iter())
            .flat_map(|c| c["problems"].as_array().into_iter().flatten())
            .filter_map(|p| p["code"].as_str())
            .collect();
        for code in [
            "segment_without_cards",
            "segment_on_card_step",
            "segment_before_misplaced",
            "segment_after_misplaced",
            "segment_skippable",
            "after_cadence_without_after",
        ] {
            assert!(codes.contains(&code), "{code}");
        }
        Ok(())
    }

    /// An explicit `segment: main` is the same as no mark, both ways round.
    #[test]
    fn an_explicit_main_is_the_same_as_no_mark() -> TestResult {
        let mut changed = 0;
        for case in cases()? {
            let steps: Vec<FlowTurnDef> = serde_json::from_value(case["turns"].clone())?;
            let mut flipped = steps.clone();
            for step in &mut flipped {
                step.segment = match step.segment {
                    None => Some(StepSegment::Main),
                    Some(StepSegment::Main) => None,
                    mark @ Some(StepSegment::Before | StepSegment::After) => mark,
                };
            }
            changed += usize::from(flipped != steps);
            let (want, got) = (mixed_step_problems(&steps), mixed_step_problems(&flipped));
            assert_eq!(got, want, "{}", case["name"]);
        }
        assert!(changed >= 8, "cases with a step to flip");
        Ok(())
    }

    #[test]
    fn every_shipped_flow_has_no_mixed_step_problem() -> TestResult {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../definitions/flows");
        let mut flows = 0;
        for entry in std::fs::read_dir(root)? {
            let config: FlowConfigFile =
                serde_json::from_str(&std::fs::read_to_string(entry?.path())?)?;
            let found = mixed_step_problems(&config.turns);
            assert!(found.is_empty(), "{}: {found:?}", config.flow_id);
            flows += 1;
        }
        assert!(flows >= 10);
        Ok(())
    }
}
