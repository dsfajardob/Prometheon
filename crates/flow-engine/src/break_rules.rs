//! Break rules (ROUND-02B): the rules of a flow's `repeat` checked against what each node
//! returns, decided over the values one round of a session kept, and the sentence of the rule
//! that holds. Pure functions over immutable data: no store, no file, no clock.

use std::{collections::BTreeMap, ops::Range};

use flow_contracts::{
    BREAK_RULE_REASON_MAX_CHARS, BreakRule, ContextRef, FlowContextSnapshot, NodeId,
    OutputContract, RuleEnds, STOP_REASON_MAX_CHARS, ValidationDiagnostic, ValidationSeverity,
};
use serde_json::Value;

use crate::{
    conditions::MAX_CONDITION_LEN,
    expr::{Expr, eval_expr, parse_rule, rule_names},
    flow_context::{
        ContextRefCheck, check_context_ref, context_ref_problem_text, context_ref_text,
        parse_context_ref, resolve_context_ref,
    },
    session_engine::rounds::RuleHit,
};

/// What is wrong with `rules`, by rule: an empty, too long or unreadable condition, a name it
/// reads that no node gives (`contracts` from `node_contracts`), a too long reason or a name the
/// reason quotes that no node gives. A name of data with no declared fields only warns.
#[must_use]
pub fn break_rule_problems(
    rules: &[BreakRule],
    contracts: &BTreeMap<NodeId, OutputContract>,
) -> Vec<ValidationDiagnostic> {
    use ValidationSeverity::{Error, Warning};
    let mut found = Vec::new();
    for (idx, rule) in rules.iter().enumerate() {
        let n = format!("Rule {}", idx + 1);
        let mut add = |severity, code: &str, message| {
            found.push(ValidationDiagnostic {
                severity,
                code: code.to_owned(),
                message,
                node_id: None,
                edge_id: None,
                turn_id: None,
                loop_id: None,
            });
        };
        let when = rule.when.trim();
        if when.is_empty() {
            add(
                Error,
                "break_rule_empty",
                format!("{n}: write a condition."),
            );
        } else if when.chars().count() > MAX_CONDITION_LEN {
            let message =
                format!("{n}: the condition is longer than {MAX_CONDITION_LEN} characters.");
            add(Error, "break_rule_too_long", message);
        } else {
            match parse_rule(when) {
                Err(error) => add(Error, "break_rule_invalid", format!("{n}: {error}")),
                Ok(expr) => {
                    for name in rule_names(&expr) {
                        let text = context_ref_text(name);
                        match check_context_ref(name, contracts) {
                            ContextRefCheck::Known => {}
                            ContextRefCheck::Refused(problem) => {
                                let message =
                                    format!("{n}: {}", context_ref_problem_text(&problem, &text));
                                add(Error, "break_rule_name", message);
                            }
                            ContextRefCheck::Unchecked => {
                                if let ContextRef::Node { node_id, .. }
                                | ContextRef::Previous { node_id, .. } = name
                                {
                                    let message = format!(
                                        "{n} reads '{text}', which '{node_id}' does not declare. \
                                         The rule is skipped while that value is missing."
                                    );
                                    add(Warning, "break_rule_unchecked_name", message);
                                }
                            }
                        }
                    }
                }
            }
        }
        let reason = rule.reason.as_deref().unwrap_or("");
        if reason.chars().count() > BREAK_RULE_REASON_MAX_CHARS {
            let message =
                format!("{n}: the reason is longer than {BREAK_RULE_REASON_MAX_CHARS} characters.");
            add(Error, "break_rule_reason_too_long", message);
            continue;
        }
        for range in braced(reason) {
            let text = &reason[range.start + 1..range.end - 1];
            let problem = match parse_context_ref(text) {
                Err(problem) => Some(problem),
                Ok(name) => match check_context_ref(&name, contracts) {
                    ContextRefCheck::Refused(problem) => Some(problem),
                    ContextRefCheck::Known | ContextRefCheck::Unchecked => None,
                },
            };
            if let Some(problem) = problem {
                let sentence = context_ref_problem_text(&problem, text);
                let message = format!("{n}: the reason names '{text}': {sentence}");
                add(Error, "break_rule_reason_name", message);
            }
        }
    }
    found
}

/// The rule that holds over `snapshot`, `None` when none does. A rule with a name that has no
/// value yet is not checked. When several hold, one that ends the session wins, then the first
/// in the file.
#[must_use]
pub fn eval_break_rules(rules: &[BreakRule], snapshot: &FlowContextSnapshot) -> Option<RuleHit> {
    let held: Vec<(usize, &BreakRule)> = (rules.iter().enumerate())
        .filter(|(_, rule)| holds(&rule.when, snapshot) == Some(true))
        .collect();
    let (idx, rule) = (held.iter())
        .find(|(_, rule)| rule.ends == RuleEnds::Session)
        .or(held.first())
        .copied()?;
    let written = rule.reason.as_deref().map(str::trim);
    let reason = match written.filter(|r| !r.is_empty()) {
        Some(template) => rule_reason(template, snapshot),
        None => cut(format!("Rule {} held: {}", idx + 1, rule.when.trim())),
    };
    Some(RuleHit {
        index: u32::try_from(idx).unwrap_or(u32::MAX),
        ends: rule.ends,
        reason,
    })
}

/// The reason with each `{name}` replaced by its value (nothing when it has none), cut at
/// [`STOP_REASON_MAX_CHARS`] characters.
#[must_use]
pub fn rule_reason(template: &str, snapshot: &FlowContextSnapshot) -> String {
    let mut out = String::new();
    let mut last = 0;
    for range in braced(template) {
        out.push_str(&template[last..range.start]);
        let name = &template[range.start + 1..range.end - 1];
        let value = parse_context_ref(name)
            .ok()
            .and_then(|name| resolve_context_ref(&name, snapshot));
        match value {
            Some(Value::String(text)) => out.push_str(&text),
            Some(Value::Null) | None => {}
            Some(
                value @ (Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_)),
            ) => out.push_str(&value.to_string()),
        }
        last = range.end;
    }
    out.push_str(&template[last..]);
    cut(out)
}

/// Whether the rule `when` holds over `snapshot`: `None` when it cannot be read or a name it
/// reads has no value yet.
fn holds(when: &str, snapshot: &FlowContextSnapshot) -> Option<bool> {
    let bound = bind(&parse_rule(when).ok()?, snapshot)?;
    Some(eval_expr(&bound, &Value::Null))
}

/// `expr` with every name replaced by its value; `None` when one has none.
fn bind(expr: &Expr, snapshot: &FlowContextSnapshot) -> Option<Expr> {
    let boxed = |expr: &Expr| bind(expr, snapshot).map(Box::new);
    Some(match expr {
        Expr::Name(name) => Expr::Literal(resolve_context_ref(name, snapshot)?),
        Expr::Literal(_) | Expr::Path { .. } => expr.clone(),
        Expr::List(items) => Expr::List(
            (items.iter())
                .map(|item| bind(item, snapshot))
                .collect::<Option<_>>()?,
        ),
        Expr::Not(inner) => Expr::Not(boxed(inner)?),
        Expr::Binary { op, left, right } => Expr::Binary {
            op: *op,
            left: boxed(left)?,
            right: boxed(right)?,
        },
    })
}

/// The byte ranges of every `{name}` in `text`: a `{`, no brace, then a `}`.
fn braced(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut open = None;
    for (at, ch) in text.char_indices() {
        if ch == '{' {
            open = Some(at);
        } else if ch == '}'
            && let Some(start) = open.take()
        {
            found.push(start..at + 1);
        }
    }
    found
}

/// At most [`STOP_REASON_MAX_CHARS`] characters of `text`.
fn cut(mut text: String) -> String {
    if let Some((at, _)) = text.char_indices().nth(STOP_REASON_MAX_CHARS) {
        text.truncate(at);
    }
    text
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use flow_contracts::ContextNodeValue;
    use serde_json::json;

    use super::*;
    use crate::{
        conditions::parse_condition, dashboard_pins::RoundOutputSample, expr::parse_expr,
        flow_context::context_snapshot,
    };

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const TRADING: [&str; 3] = [
        r#"risk.verdict == "fail""#,
        "execution.stocks <= 0",
        "round >= 10 and execution.fill_price < 100",
    ];

    fn rule(when: &str, ends: RuleEnds, reason: Option<&str>) -> BreakRule {
        BreakRule {
            when: when.to_owned(),
            ends,
            reason: reason.map(str::to_owned),
        }
    }

    fn contracts() -> Result<BTreeMap<NodeId, OutputContract>, serde_json::Error> {
        serde_json::from_value(json!({
            "risk": { "kind": "verdict" },
            "execution": { "kind": "data", "json_schema": null, "fields": [
                { "name": "stocks", "field_type": "number" },
                { "name": "fill_price", "field_type": "number" } ] },
            "news": { "kind": "data", "json_schema": null },
        }))
    }

    /// Round `round` where `risk` failed with two findings and `execution` holds `now`.
    fn snapshot(round: u32, now: Value, before: Value) -> FlowContextSnapshot {
        let data = |value: Value| ContextNodeValue::Data {
            fields: value
                .as_object()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .collect(),
        };
        let verdict = ContextNodeValue::Verdict {
            passed: false,
            findings: vec!["too risky".to_owned(), "no stop loss".to_owned()],
        };
        FlowContextSnapshot {
            input: "Trade".to_owned(),
            round: NonZeroU32::new(round).unwrap_or(NonZeroU32::MIN),
            nodes: BTreeMap::from([
                (NodeId::from("risk"), verdict),
                (NodeId::from("execution"), data(now)),
            ]),
            previous: BTreeMap::from([(NodeId::from("execution"), data(before))]),
            given: None,
        }
    }

    #[test]
    fn the_trading_rules_parse_as_rules_and_stay_refused_as_edge_conditions() -> TestResult {
        let names: Vec<Vec<String>> = (TRADING.iter())
            .map(|text| {
                let expr = parse_rule(text).map_err(|e| e.to_string())?;
                Ok(rule_names(&expr)
                    .into_iter()
                    .map(context_ref_text)
                    .collect())
            })
            .collect::<Result<_, String>>()?;
        assert_eq!(
            names,
            [
                vec!["risk.verdict"],
                vec!["execution.stocks"],
                vec!["round", "execution.fill_price"]
            ]
        );
        for text in TRADING {
            assert!(parse_condition(text).is_err(), "{text}");
            assert!(parse_expr(text).is_err(), "{text}");
        }
        // The roots of an edge condition mean nothing in a rule; a bad name is the parser's sentence.
        assert!(matches!(
            parse_rule("risk == 1").map_err(|e| e.to_string()),
            Err(m) if m.starts_with("'risk' needs a part after a dot")
        ));
        Ok(())
    }

    #[test]
    fn a_rule_is_checked_against_what_each_node_returns() -> TestResult {
        let rules = [
            rule(
                "ghost.price > 1 or execution.volume > 2",
                RuleEnds::Round,
                None,
            ),
            rule(
                "news.headline == 'x' and round >= 2",
                RuleEnds::Round,
                Some("{news.headline} {ghost.x}"),
            ),
            rule(
                "execution.stocks <=",
                RuleEnds::Session,
                Some(&"x".repeat(201)),
            ),
            rule(
                TRADING[0],
                RuleEnds::Round,
                Some("Rejected: {risk.findings}"),
            ),
        ];
        let got: Vec<(ValidationSeverity, String, String)> =
            (break_rule_problems(&rules, &contracts()?).into_iter())
                .map(|d| (d.severity, d.code, d.message))
                .collect();
        let (e, w) = (ValidationSeverity::Error, ValidationSeverity::Warning);
        let ghost = "No agent or code node 'ghost' is in this flow, or it is switched off";
        let want = [
            (e, "break_rule_name", format!("Rule 1: {ghost}")),
            (e, "break_rule_name", "Rule 1: 'execution' does not declare a field 'volume'".to_owned()),
            (w, "break_rule_unchecked_name", "Rule 2 reads 'news.headline', which 'news' does not declare. The rule is skipped while that value is missing.".to_owned()),
            (e, "break_rule_reason_name", format!("Rule 2: the reason names 'ghost.x': {ghost}")),
            (e, "break_rule_invalid", "Rule 3: unexpected end of expression".to_owned()),
            (e, "break_rule_reason_too_long", "Rule 3: the reason is longer than 200 characters.".to_owned()),
        ];
        let want: Vec<_> = want
            .into_iter()
            .map(|(s, c, m)| (s, c.to_owned(), m))
            .collect();
        assert_eq!(got, want);
        Ok(())
    }

    #[test]
    fn a_rule_answers_only_when_every_name_it_reads_has_a_value() {
        let now = snapshot(2, json!({ "stocks": 0, "fill_price": 99.5 }), json!({}));
        for (when, want) in [
            (TRADING[0], Some(true)),
            (TRADING[1], Some(true)),
            (TRADING[2], Some(false)),
            ("not (ghost.verdict == 'fail')", None),
            (
                "execution.stocks <= 0 or previous.execution.fill_price > 1",
                None,
            ),
            ("execution.stocks < 'a'", Some(false)),
        ] {
            assert_eq!(holds(when, &now), want, "{when}");
        }
    }

    #[test]
    fn a_rule_that_ends_the_session_wins_then_the_first_in_the_file() {
        let now = snapshot(10, json!({ "stocks": 0, "fill_price": 99 }), json!({}));
        let round = |when: &str, reason| rule(when, RuleEnds::Round, reason);
        let rules = [
            round("round == 1", None),
            round(TRADING[2], Some("Cheap: {execution.fill_price}")),
            round(TRADING[0], Some("Rejected: {risk.findings}")),
            rule(TRADING[1], RuleEnds::Session, None),
            rule("round >= 10", RuleEnds::Session, Some("Ten rounds")),
        ];
        let hit = |index, ends, reason: &str| {
            Some(RuleHit {
                index,
                ends,
                reason: reason.to_owned(),
            })
        };
        let session = "Rule 4 held: execution.stocks <= 0";
        assert_eq!(
            eval_break_rules(&rules, &now),
            hit(3, RuleEnds::Session, session)
        );
        assert_eq!(
            eval_break_rules(&rules[..3], &now),
            hit(1, RuleEnds::Round, "Cheap: 99")
        );
        assert_eq!(eval_break_rules(&rules[..1], &now), None);
    }

    #[test]
    fn a_reason_quotes_its_values_and_is_cut_at_500_characters() {
        let now = snapshot(3, json!({ "stocks": 4 }), json!({}));
        let findings = "Rejected: too risky\nno stop loss";
        assert_eq!(rule_reason("Rejected: {risk.findings}", &now), findings);
        assert_eq!(
            rule_reason(
                "Left {execution.stocks}, was {previous.execution.stocks}{x",
                &now
            ),
            "Left 4, was {x"
        );
        let long = format!("{{risk.findings}}{}", "é".repeat(600));
        assert_eq!(
            rule_reason(&long, &now).chars().count(),
            STOP_REASON_MAX_CHARS
        );
    }

    #[test]
    fn previous_has_no_value_in_round_one_and_round_ones_value_in_round_two() {
        let samples = |price: f64| {
            vec![RoundOutputSample {
                step_id: None,
                node_id: Some(NodeId::from("execution")),
                contract: contracts()
                    .ok()
                    .and_then(|c| c.get(&NodeId::from("execution")).cloned()),
                value: json!({ "stocks": 1, "fill_price": price }),
            }]
        };
        let rules = [rule(
            "previous.execution.fill_price < 100",
            RuleEnds::Round,
            Some("{previous.execution.fill_price}"),
        )];
        let one = context_snapshot("Trade", NonZeroU32::MIN, &samples(1.0), &samples(50.0));
        assert_eq!(eval_break_rules(&rules, &one), None);
        let two = NonZeroU32::new(2).unwrap_or(NonZeroU32::MIN);
        let two = context_snapshot("Trade", two, &samples(120.0), &samples(50.5));
        let hit = eval_break_rules(&rules, &two).map(|h| h.reason);
        assert_eq!(hit.as_deref(), Some("50.5"));
    }
}
