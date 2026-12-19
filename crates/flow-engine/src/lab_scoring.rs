//! Pure Prompt Lab scoring (FTR-LABSCORE): rubric validation, a judge's rubric scores checked
//! against the rubric, and each arm's evidence from stored cells, marks and verdicts. Every kind of
//! evidence stays its own column, never blended into one number (D-089). No I/O and no clock.

use std::{cmp::Ordering, collections::BTreeSet};

use flow_contracts::{
    FieldValidationError, JudgeOutcome, JudgeVerdict, LabArm, LabCell, LabCellStatus,
    LabCriterionMean, LabExperiment, LabMark, LabMarkKind, LabRubric, LabScoreCaution, TokenUsage,
    VariantScore,
};

use crate::{collect_secret_pattern_hits, prompt_lab::JudgeReading};

/// A score under this on a must-pass criterion fails the output.
pub const RUBRIC_PASS_SCORE: u32 = 3;
/// A result on fewer finished cases carries [`LabScoreCaution::FewCases`].
pub const MIN_SCORED_CASES: u32 = 5;

fn refuse(field: String, code: &str, message: &str) -> Result<(), FieldValidationError> {
    Err(FieldValidationError {
        field,
        code: code.to_owned(),
        message: message.to_owned(),
    })
}

/// Checks a rubric: at least one criterion, ids of 1 to 64 ASCII letters, digits, `-` or `_`
/// used once, positive finite weights, and no secret in an id or label. Fields are named from
/// `rubric`.
///
/// # Errors
/// The first offending field.
pub fn validate_rubric(rubric: &LabRubric) -> Result<(), FieldValidationError> {
    if rubric.criteria.is_empty() {
        return refuse(
            "rubric.criteria".into(),
            "empty",
            "A rubric needs a criterion",
        );
    }
    if rubric.criteria.len() > RUBRIC_CRITERIA {
        let msg = "A rubric has at most 20 criteria";
        return refuse("rubric.criteria".into(), "too_many", msg);
    }
    let mut seen = BTreeSet::new();
    for (i, c) in rubric.criteria.iter().enumerate() {
        let at = |f: &str| format!("rubric.criteria[{i}].{f}");
        let id = c.criterion_id.as_str();
        let safe = (1..=64).contains(&id.len())
            && id
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'));
        if !safe {
            let msg = "An id is 1 to 64 letters, digits, '-' or '_'";
            return refuse(at("criterion_id"), "unsafe_id", msg);
        }
        if !seen.insert(id) {
            return refuse(at("criterion_id"), "duplicate_id", "Used twice");
        }
        if c.label.trim().is_empty() {
            return refuse(at("label"), "empty_label", "Say what the judge scores");
        }
        if c.label.chars().count() > RUBRIC_LABEL_CHARS {
            let msg = "A label is at most 200 characters";
            return refuse(at("label"), "too_long", msg);
        }
        if !(c.weight.is_finite() && c.weight > 0.0) {
            return refuse(at("weight"), "non_positive_weight", "A weight is above 0");
        }
        for (field, text) in [("criterion_id", id), ("label", c.label.as_str())] {
            if !collect_secret_pattern_hits(text).is_empty() {
                return refuse(at(field), "forbidden_secret", "This field holds a secret");
            }
        }
    }
    Ok(())
}

/// The longest criterion label a rubric takes, so the judge prompt stays bounded.
const RUBRIC_LABEL_CHARS: usize = 200;
/// The most criteria a rubric takes, which with the label cap bounds the judge prompt.
const RUBRIC_CRITERIA: usize = 20;

/// The criteria a judge is asked to score, as (id, label): the rubric's, or none for general
/// quality.
#[must_use]
pub fn rubric_criteria(exp: &LabExperiment) -> Vec<(String, String)> {
    (exp.rubric.iter().flat_map(|r| &r.criteria))
        .map(|c| (c.criterion_id.clone(), c.label.clone()))
        .collect()
}

/// A judge's reading checked against the rubric: scores of criteria the rubric does not name are
/// dropped (off-scale ones already were); a criterion left unscored, must-pass or not, simply has
/// no score, never a guessed one. A reply that leaves either output without one rubric score is
/// no verdict.
#[must_use]
pub fn check_rubric_reading(rubric: &LabRubric, mut reading: JudgeReading) -> JudgeReading {
    if matches!(reading.outcome, JudgeOutcome::NoVerdict { .. }) {
        return reading;
    }
    let known = |id: &str| rubric.criteria.iter().any(|c| c.criterion_id == id);
    for arm in &mut reading.scores {
        arm.criteria.retain(|c| known(&c.criterion));
    }
    reading.scores.retain(|arm| !arm.criteria.is_empty());
    if reading.scores.len() < 2 {
        reading.outcome = JudgeOutcome::NoVerdict {
            reason: "the judge scored no rubric criterion for an output".to_owned(),
        };
        reading.scores.clear();
    }
    reading
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// The mean of `values`; `None` when there are none.
fn mean(values: impl ExactSizeIterator<Item = f64>) -> Option<f64> {
    let n = f64::from(count(values.len()));
    (n > 0.0).then(|| values.sum::<f64>() / n)
}

fn mark_value(marks: &[LabMark], case: &flow_contracts::LabCaseId, arm: &LabArm) -> i8 {
    let mark = marks
        .iter()
        .find(|m| &m.cell.case_id == case && &m.cell.arm == arm);
    match mark.map(|m| m.mark) {
        Some(LabMarkKind::Good) => 1,
        Some(LabMarkKind::Bad) => -1,
        None => 0,
    }
}

/// Whether the user's marks on both compared cells disagree with the judge; `None` when the user
/// marked neither or the judge gave no verdict.
fn disagrees(v: &JudgeVerdict, marks: &[LabMark]) -> Option<bool> {
    let [a, b] = &v.compared;
    let (ma, mb) = (
        mark_value(marks, &v.case_id, a),
        mark_value(marks, &v.case_id, b),
    );
    if ma == 0 && mb == 0 {
        return None;
    }
    let user = match ma.cmp(&mb) {
        Ordering::Greater => Some(a),
        Ordering::Less => Some(b),
        Ordering::Equal => None,
    };
    match &v.outcome {
        JudgeOutcome::Winner { arm } => Some(user != Some(arm)),
        JudgeOutcome::Tie => Some(user.is_some()),
        JudgeOutcome::NoVerdict { .. } => None,
    }
}

fn is_finished(c: &LabCell) -> bool {
    matches!(c.status, LabCellStatus::Succeeded | LabCellStatus::Failed)
}

fn score_arm(
    exp: &LabExperiment,
    arm: LabArm,
    cells: &[LabCell],
    marks: &[LabMark],
    verdicts: &[JudgeVerdict],
) -> VariantScore {
    let finished: Vec<&LabCell> = (cells.iter())
        .filter(|c| c.cell.arm == arm)
        .filter(|c| is_finished(c))
        .collect();
    let checks: Vec<bool> = (finished.iter())
        .filter_map(|c| c.output_check.as_ref().map(|r| r.passed()))
        .collect();
    let passing = (finished.iter())
        .filter(|c| c.status == LabCellStatus::Succeeded)
        .filter(|c| c.output_check.as_ref().is_none_or(|r| r.passed()))
        .count();
    let durations: Vec<u64> = finished.iter().filter_map(|c| c.duration_ms).collect();
    let ran: Vec<&&LabCell> = finished.iter().filter(|c| c.usage.is_some()).collect();
    let tokens = (ran.iter()).fold(TokenUsage::default(), |t, c| {
        t.saturating_add(&c.usage.unwrap_or_default())
    });
    let cost = (!ran.is_empty())
        .then(|| {
            ran.iter()
                .map(|c| c.estimated_cost_usd)
                .sum::<Option<f64>>()
        })
        .flatten();
    let judged: Vec<&JudgeVerdict> = verdicts
        .iter()
        .filter(|v| v.compared.contains(&arm))
        .collect();
    let outcomes = |f: fn(&JudgeOutcome, &LabArm) -> bool| {
        count(judged.iter().filter(|v| f(&v.outcome, &arm)).count())
    };
    let mut rubric_criteria = Vec::new();
    let (mut weighted, mut weights) = (0.0, 0.0);
    for c in exp.rubric.iter().flat_map(|r| &r.criteria) {
        let scores: Vec<u32> = (judged.iter().flat_map(|v| &v.scores))
            .filter(|s| s.arm == arm)
            .flat_map(|s| &s.criteria)
            .filter(|s| s.criterion == c.criterion_id)
            .map(|s| s.score)
            .collect();
        let mean = mean(scores.iter().map(|&s| f64::from(s)));
        if let Some(m) = mean {
            (weighted, weights) = (weighted + m * c.weight, weights + c.weight);
        }
        let failed = scores
            .iter()
            .filter(|&&s| c.must_pass && s < RUBRIC_PASS_SCORE);
        rubric_criteria.push(LabCriterionMean {
            criterion_id: c.criterion_id.clone(),
            mean,
            scored: count(scores.len()),
            failed_must_pass: count(failed.count()),
        });
    }
    let opinions: Vec<bool> = judged.iter().filter_map(|v| disagrees(v, marks)).collect();
    let disagreed = count(opinions.iter().filter(|&&d| d).count());
    let mut cautions = Vec::new();
    if count(finished.len()) < MIN_SCORED_CASES {
        cautions.push(LabScoreCaution::FewCases {
            cases: count(finished.len()),
            needed: MIN_SCORED_CASES,
        });
    }
    if disagreed * 2 > count(opinions.len()) {
        cautions.push(LabScoreCaution::JudgeDisagreesWithUser {
            disagreed,
            compared: count(opinions.len()),
        });
    }
    let marked = |k: LabMarkKind| {
        count(
            marks
                .iter()
                .filter(|m| m.cell.arm == arm && m.mark == k)
                .count(),
        )
    };
    VariantScore {
        cases: count(finished.len()),
        checks_run: count(checks.len()),
        checks_passed: count(checks.iter().filter(|&&p| p).count()),
        rubric_mean: (weights > 0.0).then(|| weighted / weights),
        rubric_criteria,
        judge_wins: outcomes(|o, a| matches!(o, JudgeOutcome::Winner { arm } if arm == a)),
        judge_losses: outcomes(|o, a| matches!(o, JudgeOutcome::Winner { arm } if arm != a)),
        judge_ties: outcomes(|o, _| matches!(o, JudgeOutcome::Tie)),
        marks_good: marked(LabMarkKind::Good),
        marks_bad: marked(LabMarkKind::Bad),
        // Durations are far under 2^53 ms, so the conversion is exact.
        #[allow(clippy::cast_precision_loss)]
        mean_duration_ms: mean(durations.iter().map(|&d| d as f64)),
        tokens,
        cost_per_passing_output_usd: cost
            .filter(|_| passing > 0)
            .map(|c| c / f64::from(count(passing))),
        estimated_cost_usd: cost,
        cautions,
        arm,
    }
}

/// Each arm's evidence, the baseline first and then the variants in order, from what is stored:
/// no run starts. Rubric means come from the judges' scores of the experiment's rubric criteria;
/// only marks on a stored finished cell count.
#[must_use]
pub fn score_experiment(
    exp: &LabExperiment,
    cells: &[LabCell],
    marks: &[LabMark],
    verdicts: &[JudgeVerdict],
) -> Vec<VariantScore> {
    let variants = exp.variants.iter().map(|v| LabArm::Variant {
        variant_id: v.variant_id.clone(),
    });
    let marks: Vec<LabMark> = (marks.iter())
        .filter(|m| cells.iter().any(|c| c.cell == m.cell && is_finished(c)))
        .cloned()
        .collect();
    std::iter::once(LabArm::Baseline)
        .chain(variants)
        .map(|arm| score_arm(exp, arm, cells, &marks, verdicts))
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::unblind_judge_verdict;
    use serde_json::{Value, json};

    const KEY: &str = "sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGH";
    const V0: fn() -> Value = || json!({"kind": "variant", "variant_id": "v0"});
    const BASE: fn() -> Value = || json!({"kind": "baseline"});

    fn rubric() -> Value {
        json!({"criteria": [
            {"criterion_id": "clarity", "label": "Clear", "weight": 2.0, "must_pass": true},
            {"criterion_id": "brevity", "label": "Brief", "weight": 1.0}]})
    }

    fn exp(cases: usize) -> LabExperiment {
        let cases: Vec<Value> = (0..cases)
            .map(|i| json!({"case_id": format!("c{i}"), "label": "L", "input": {"kind": "written", "text": "T"}}))
            .collect();
        serde_json::from_value(json!({"experiment_id": "lab_1", "name": "N",
            "target": {"kind": "agent_main_prompt", "agent_id": "a"}, "cases": cases,
            "variants": [{"variant_id": "v0", "label": "B", "text": "T"}],
            "scoring": {"kind": "checks_only"}, "limits": {"max_runs": 99},
            "created_at_utc_ms": 1, "rubric": rubric()}))
        .unwrap()
    }

    /// A cell: `check` is `None` for no check, else whether it passed; `cost` may be missing.
    fn cell(
        case: usize,
        arm: Value,
        ok: bool,
        check: Option<bool>,
        ms: u64,
        cost: Value,
    ) -> LabCell {
        let findings = match check {
            Some(false) => json!([{"severity": "error", "message": "no"}]),
            Some(true) | None => json!([]),
        };
        let mut c = json!({"cell": {"experiment_id": "lab_1", "case_id": format!("c{case}"), "arm": arm},
            "status": {"kind": if ok { "succeeded" } else { "failed" }}, "duration_ms": ms,
            "usage": {"input_tokens": ms / 100, "output_tokens": ms / 200}, "estimated_cost_usd": cost,
            "output_check": {"findings": findings}});
        if check.is_none() {
            c.as_object_mut().unwrap().remove("output_check");
        }
        serde_json::from_value(c).unwrap()
    }

    fn mark(case: usize, arm: Value, good: bool) -> LabMark {
        serde_json::from_value(
            json!({"cell": {"experiment_id": "lab_1", "case_id": format!("c{case}"),
            "arm": arm}, "mark": if good { "good" } else { "bad" }, "marked_at_utc_ms": 1}),
        )
        .unwrap()
    }

    /// A verdict on `[baseline, v0]`; `scores` are (arm, criterion, score).
    fn verdict(case: usize, outcome: Value, scores: &[(Value, &str, u32)]) -> JudgeVerdict {
        let scores: Vec<Value> = (scores.iter())
            .map(|(arm, c, s)| json!({"arm": arm, "criteria": [{"criterion": c, "score": s, "out_of": 5, "reason": ""}]}))
            .collect();
        serde_json::from_value(
            json!({"experiment_id": "lab_1", "case_id": format!("c{case}"),
            "compared": [BASE(), V0()], "outcome": outcome, "judge_agent_id": "j",
            "judge_run_id": "r", "scores": scores, "summary": ""}),
        )
        .unwrap()
    }

    #[test]
    fn rubrics_need_positive_weights_unique_safe_ids_and_no_secret() {
        let with = |path: &str, v: Value| {
            let mut r = rubric();
            if let Some(slot) = r.pointer_mut(path) {
                *slot = v;
            }
            validate_rubric(&serde_json::from_value(r).unwrap()).map_err(|e| (e.field, e.code))
        };
        let refused = |f: &str, c: &str| Err((format!("rubric.criteria[1].{f}"), c.to_owned()));
        assert_eq!(with("/x", json!(0)), Ok(()));
        assert_eq!(
            with("/criteria/1/weight", json!(0.0)),
            refused("weight", "non_positive_weight")
        );
        assert_eq!(
            with("/criteria/1/weight", json!(-1.0)),
            refused("weight", "non_positive_weight")
        );
        assert_eq!(
            with("/criteria/1/criterion_id", json!("clarity")),
            refused("criterion_id", "duplicate_id")
        );
        assert_eq!(
            with("/criteria/1/criterion_id", json!("a b")),
            refused("criterion_id", "unsafe_id")
        );
        assert_eq!(
            with("/criteria/1/label", json!(KEY)),
            refused("label", "forbidden_secret")
        );
        assert_eq!(
            with("/criteria/1/label", json!("x".repeat(201))),
            refused("label", "too_long")
        );
        assert_eq!(
            with("/criteria/1/label", json!("  ")),
            refused("label", "empty_label")
        );
        let many: Vec<Value> = (0..21)
            .map(|i| json!({ "criterion_id": format!("c{i}"), "label": "x", "weight": 1.0, "must_pass": false }))
            .collect();
        let too_many = with("/criteria", json!(many)).unwrap_err();
        assert_eq!(
            too_many,
            ("rubric.criteria".to_owned(), "too_many".to_owned())
        );
        let empty = with("/criteria", json!([])).unwrap_err();
        assert_eq!(empty, ("rubric.criteria".to_owned(), "empty".to_owned()));
    }

    #[test]
    fn every_column_is_scored_apart_from_stored_records() {
        let mut cells: Vec<LabCell> = (0..5)
            .map(|i| cell(i, BASE(), true, Some(true), 1000, json!(0.01)))
            .collect();
        cells.extend([
            cell(0, V0(), true, Some(false), 2000, json!(0.02)),
            cell(1, V0(), true, Some(true), 2000, json!(0.02)),
            cell(2, V0(), true, Some(true), 2000, json!(0.02)),
            cell(3, V0(), true, Some(true), 2000, json!(0.02)),
            cell(4, V0(), false, None, 2000, json!(0.02)),
        ]);
        let verdicts = [
            verdict(
                0,
                json!({"kind": "winner", "arm": V0()}),
                &[
                    (V0(), "clarity", 4),
                    (V0(), "brevity", 2),
                    (BASE(), "clarity", 2),
                    (BASE(), "brevity", 5),
                ],
            ),
            verdict(
                1,
                json!({"kind": "tie"}),
                &[
                    (V0(), "clarity", 5),
                    (BASE(), "clarity", 3),
                    (V0(), "other", 1),
                ],
            ),
            verdict(2, json!({"kind": "winner", "arm": BASE()}), &[]),
            verdict(3, json!({"kind": "no_verdict", "reason": "x"}), &[]),
        ];
        // A mark on a cell that is not stored (case 7) does not count.
        let marks = [
            mark(0, V0(), true),
            mark(0, BASE(), false),
            mark(7, V0(), true),
        ];
        let [base, v0] =
            <[VariantScore; 2]>::try_from(score_experiment(&exp(5), &cells, &marks, &verdicts))
                .unwrap();
        let row = |s: &VariantScore| {
            (
                s.cases,
                s.checks_run,
                s.checks_passed,
                (s.judge_wins, s.judge_losses, s.judge_ties),
                (s.marks_good, s.marks_bad),
                s.mean_duration_ms,
                s.tokens.total(),
            )
        };
        assert_eq!(row(&v0), (5, 4, 3, (1, 1, 1), (1, 0), Some(2000.0), 150));
        assert_eq!(row(&base), (5, 5, 5, (1, 1, 1), (0, 1), Some(1000.0), 75));
        let near = |a: Option<f64>, b: f64| {
            assert!(a.is_some_and(|a| (a - b).abs() < 1e-9), "{a:?} vs {b}")
        };
        near(v0.estimated_cost_usd, 0.10);
        near(v0.cost_per_passing_output_usd, 0.10 / 3.0);
        near(v0.rubric_mean, (4.5 * 2.0 + 2.0) / 3.0);
        near(base.rubric_mean, (2.5 * 2.0 + 5.0) / 3.0);
        fn criteria(s: &VariantScore) -> Vec<(&str, Option<f64>, u32, u32)> {
            s.rubric_criteria
                .iter()
                .map(|c| {
                    (
                        c.criterion_id.as_str(),
                        c.mean,
                        c.scored,
                        c.failed_must_pass,
                    )
                })
                .collect()
        }
        assert_eq!(
            criteria(&v0),
            [("clarity", Some(4.5), 2, 0), ("brevity", Some(2.0), 1, 0)]
        );
        assert_eq!(
            criteria(&base),
            [("clarity", Some(2.5), 2, 1), ("brevity", Some(5.0), 1, 0)]
        );
        assert!(base.cautions.is_empty() && v0.cautions.is_empty());
    }

    #[test]
    fn few_cases_and_a_judge_the_user_disagrees_with_carry_cautions() {
        let mut cells: Vec<LabCell> = (0..3)
            .map(|i| cell(i, BASE(), true, None, 10, json!(0.01)))
            .collect();
        cells.extend((0..3).map(|i| cell(i, V0(), true, None, 10, Value::Null)));
        let wins = || json!({"kind": "winner", "arm": V0()});
        let verdicts = [
            verdict(0, wins(), &[]),
            verdict(1, wins(), &[]),
            verdict(2, json!({"kind": "tie"}), &[]),
        ];
        let marks = [
            mark(0, BASE(), true),
            mark(1, BASE(), true),
            mark(1, V0(), false),
        ];
        let scores = score_experiment(&exp(3), &cells, &marks, &verdicts);
        let few = LabScoreCaution::FewCases {
            cases: 3,
            needed: 5,
        };
        let split = LabScoreCaution::JudgeDisagreesWithUser {
            disagreed: 2,
            compared: 2,
        };
        assert_eq!(scores[1].cautions, [few.clone(), split.clone()]);
        assert_eq!(scores[0].cautions, [few, split]);
        assert_eq!(
            scores[1].estimated_cost_usd, None,
            "a run without a price makes the cost unknown"
        );
        let agreeing = [mark(0, V0(), true), mark(1, V0(), true)];
        let scores = score_experiment(&exp(3), &cells, &agreeing, &verdicts);
        assert_eq!(scores[1].cautions.len(), 1);
    }

    #[test]
    fn a_rubric_reply_keeps_only_valid_rubric_scores_and_is_never_guessed() {
        let rubric: LabRubric = serde_json::from_value(rubric()).unwrap();
        let order = [
            LabArm::Baseline,
            LabArm::Variant {
                variant_id: flow_contracts::LabVariantId::new("v0"),
            },
        ];
        let read = |scores: Value| {
            let reply = json!({"outcome": "A", "scores": scores, "summary": "s"}).to_string();
            check_rubric_reading(&rubric, unblind_judge_verdict(&order, &reply))
        };
        let s = |o: &str, c: &str, n: u32| json!({"output": o, "criterion": c, "score": n, "out_of": 5, "reason": ""});
        // B misses the must-pass `clarity` (its 9 is off scale): no clarity score for B, never guessed.
        let kept = read(json!([
            s("A", "clarity", 4),
            s("A", "speed", 3),
            s("B", "brevity", 4),
            s("B", "clarity", 9)
        ]));
        assert_eq!(
            kept.outcome,
            JudgeOutcome::Winner {
                arm: LabArm::Baseline
            }
        );
        let named: Vec<Vec<&str>> = (kept.scores.iter())
            .map(|a| a.criteria.iter().map(|c| c.criterion.as_str()).collect())
            .collect();
        assert_eq!(named, [vec!["clarity"], vec!["brevity"]]);
        for invalid in [
            json!([s("A", "speed", 3), s("B", "speed", 3)]),
            json!([s("A", "clarity", 4)]),
            json!([]),
        ] {
            let r = read(invalid);
            assert!(
                matches!(r.outcome, JudgeOutcome::NoVerdict { .. }) && r.scores.is_empty(),
                "{r:?}"
            );
        }
        let prose = check_rubric_reading(&rubric, unblind_judge_verdict(&order, "A wins"));
        assert!(matches!(prose.outcome, JudgeOutcome::NoVerdict { .. }));
    }
}
