//! Whitelisted step-transition conditions (`FlowEdge::when`).
//!
//! A condition is parsed into the safe [`Expr`] AST of [`crate::expr`] after a typed lexical
//! pass that names the first unknown identifier or operator. Nothing is ever evaluated as code:
//! there is no `eval`, no shell and no regular expression built from user text.

use flow_contracts::FlowEdge;
use serde_json::{Value, json};

use crate::expr::{Expr, eval_expr, parse_expr};

/// The longest condition accepted, in characters. Bounds parser recursion and work.
pub const MAX_CONDITION_LEN: usize = 512;

/// The names a condition may start a path with.
pub const CONDITION_ROOTS: [&str; 7] = [
    "output",
    "card",
    "tag",
    "iteration",
    "context",
    "verdict",
    "approved",
];

const KEYWORDS: [&str; 5] = ["and", "or", "not", "in", "contains"];
const LITERALS: [&str; 3] = ["true", "false", "null"];
const OPERATORS: [&str; 9] = ["==", "!=", "<", "<=", ">", ">=", "&&", "||", "!"];
const OPERATOR_CHARS: &str = "=!<>&|";

/// Why a condition was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConditionError {
    Empty,
    TooLong { len: usize, max: usize },
    UnknownIdentifier { name: String },
    UnknownOperator { op: String },
    Syntax { message: String },
}

impl std::fmt::Display for ConditionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => write!(f, "the condition is empty"),
            Self::TooLong { len, max } => {
                write!(f, "the condition is {len} characters long; at most {max}")
            }
            Self::UnknownIdentifier { name } => write!(
                f,
                "unknown name '{name}'; use {}",
                CONDITION_ROOTS.join(", ")
            ),
            Self::UnknownOperator { op } => write!(f, "unknown operator '{op}'"),
            Self::Syntax { message } => write!(f, "{message}"),
        }
    }
}

/// What a condition reads. `verdict` is derived from `output` for older flows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ConditionContext {
    pub output: Value,
    pub card: Value,
    pub tag: Value,
    pub iteration: u32,
    pub context: Value,
}

impl ConditionContext {
    fn to_json(&self) -> Value {
        let verdict = match &self.output {
            Value::Object(map) => map.get("verdict").cloned().unwrap_or(Value::Null),
            Value::String(_) => self.output.clone(),
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => Value::Null,
        };
        json!({
            "output": self.output,
            "card": self.card,
            "tag": self.tag,
            "iteration": self.iteration,
            "context": self.context,
            "verdict": verdict,
        })
    }
}

/// Parses a condition, refusing unknown identifiers and operators with a typed error.
pub fn parse_condition(raw: &str) -> Result<Expr, ConditionError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ConditionError::Empty);
    }
    let len = trimmed.chars().count();
    if len > MAX_CONDITION_LEN {
        return Err(ConditionError::TooLong {
            len,
            max: MAX_CONDITION_LEN,
        });
    }
    scan_words_and_operators(trimmed)?;
    parse_expr(trimmed).map_err(|message| ConditionError::Syntax { message })
}

/// Evaluates a parsed condition against `ctx`.
#[must_use]
pub fn evaluate_condition(expr: &Expr, ctx: &ConditionContext) -> bool {
    eval_expr(expr, &ctx.to_json())
}

/// The edges a finished step's output takes: every unconditional edge, every edge whose
/// condition holds and, when no condition held, the `is_default` edges.
pub fn route_edges<'a>(
    edges: &[&'a FlowEdge],
    ctx: &ConditionContext,
) -> Result<Vec<&'a FlowEdge>, ConditionError> {
    let mut taken = Vec::new();
    let mut defaults = Vec::new();
    let mut any_matched = false;
    for edge in edges {
        match edge
            .when
            .as_deref()
            .map(str::trim)
            .filter(|w| !w.is_empty())
        {
            Some(raw) => {
                if evaluate_condition(&parse_condition(raw)?, ctx) {
                    any_matched = true;
                    taken.push(*edge);
                }
            }
            None if edge.is_default == Some(true) => defaults.push(*edge),
            None => taken.push(*edge),
        }
    }
    if !any_matched {
        taken.extend(defaults);
    }
    Ok(taken)
}

/// Walks the condition outside string literals and names the first word or operator that is
/// not on the whitelist.
fn scan_words_and_operators(raw: &str) -> Result<(), ConditionError> {
    let chars: Vec<char> = raw.chars().collect();
    let (mut i, mut after_operand, mut after_dot) = (0, false, false);
    while let Some(&ch) = chars.get(i) {
        let start = i;
        i += 1;
        if ch.is_whitespace() {
            continue;
        }
        if ch == '"' || ch == '\'' {
            while let Some(&c) = chars.get(i) {
                i += if c == '\\' { 2 } else { 1 };
                if c == ch {
                    break;
                }
            }
            after_operand = true;
        } else if ch.is_ascii_digit()
            || (ch == '-' && !after_operand && chars.get(i).is_some_and(char::is_ascii_digit))
        {
            while chars
                .get(i)
                .is_some_and(|c| c.is_ascii_digit() || *c == '.')
            {
                i += 1;
            }
            (after_operand, after_dot) = (true, false);
        } else if ch.is_ascii_alphabetic() || ch == '_' {
            while chars
                .get(i)
                .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let is_operand = after_dot
                || CONDITION_ROOTS.contains(&word.as_str())
                || LITERALS.contains(&word.as_str());
            if !is_operand && !KEYWORDS.contains(&word.as_str()) {
                return Err(if after_operand {
                    ConditionError::UnknownOperator { op: word }
                } else {
                    ConditionError::UnknownIdentifier { name: word }
                });
            }
            (after_operand, after_dot) = (is_operand, false);
        } else if OPERATOR_CHARS.contains(ch) {
            while chars.get(i).is_some_and(|c| OPERATOR_CHARS.contains(*c)) {
                i += 1;
            }
            let op: String = chars[start..i].iter().collect();
            if !OPERATORS.contains(&op.as_str()) {
                return Err(ConditionError::UnknownOperator { op });
            }
            after_operand = false;
        } else if ch == '.' {
            after_dot = true;
        } else if ch == ')' || ch == ']' {
            after_operand = true;
        } else if ch == '(' || ch == '[' || ch == ',' {
            after_operand = false;
        } else {
            return Err(ConditionError::UnknownOperator { op: ch.to_string() });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use flow_contracts::{EdgeKind, NodeId, PortId};
    use serde_json::json;

    use super::*;

    #[test]
    fn parses_whitelisted_conditions_and_refuses_the_rest() {
        let ctx = ConditionContext {
            output: json!({"verdict": "approved", "score": 0.9, "files": ["a.rs"]}),
            card: json!({"title": "Login", "tags": ["auth"]}),
            tag: json!("fast"),
            iteration: 2,
            context: json!({"node_id": "qa"}),
        };
        for (raw, want) in [
            ("output.score >= 0.8 && verdict == 'approved'", true),
            ("iteration < 2 or tag == \"slow\"", false),
            (
                "'auth' in card.tags and not (context.node_id != 'qa')",
                true,
            ),
            ("output.files contains 'a.rs'", true),
            ("iteration >= -1", true),
        ] {
            let expr = parse_condition(raw).map_err(|e| e.to_string());
            assert_eq!(
                expr.map(|e| evaluate_condition(&e, &ctx)),
                Ok(want),
                "{raw}"
            );
        }
        let name = |n: &str| ConditionError::UnknownIdentifier { name: n.to_owned() };
        let op = |o: &str| ConditionError::UnknownOperator { op: o.to_owned() };
        for (raw, want) in [
            ("   ", ConditionError::Empty),
            ("secrets.key == 1", name("secrets")),
            ("output.a matches 'x'", op("matches")),
            ("output.a = 1", op("=")),
            ("iteration + 1 > 2", op("+")),
            ("tag === 'x'", op("===")),
            ("output.a; rm -rf", op(";")),
            ("system('ls')", name("system")),
        ] {
            assert_eq!(parse_condition(raw).err(), Some(want), "{raw}");
        }
        assert!(matches!(
            parse_condition("(tag == 'a'"),
            Err(ConditionError::Syntax { .. })
        ));
        let long = format!("tag == '{}'", "x".repeat(MAX_CONDITION_LEN));
        assert!(matches!(
            parse_condition(&long),
            Err(ConditionError::TooLong { .. })
        ));
    }

    #[test]
    fn routes_conditional_edges_with_default_fallback() {
        let edge = |id: &str, when: Option<&str>, is_default: Option<bool>| FlowEdge {
            id: id.to_owned(),
            source_node: NodeId::from("review"),
            source_port: PortId::from("result"),
            target_node: NodeId::from(id),
            target_port: PortId::from("prompt"),
            kind: EdgeKind::Forward,
            interaction: None,
            when: when.map(str::to_owned),
            is_default,
            fan_out: None,
            handoff_mode: None,
        };
        let (ship, fix, other, log) = (
            edge("ship", Some("verdict == 'approved'"), None),
            edge("fix", Some("verdict == 'rejected'"), None),
            edge("other", None, Some(true)),
            edge("log", None, None),
        );
        let edges = [&ship, &fix, &other, &log];
        let ids = |verdict: &str| -> Result<Vec<String>, ConditionError> {
            let ctx = ConditionContext {
                output: json!({ "verdict": verdict }),
                ..ConditionContext::default()
            };
            Ok(route_edges(&edges, &ctx)?
                .iter()
                .map(|e| e.id.clone())
                .collect())
        };
        assert_eq!(ids("approved"), Ok(vec!["ship".into(), "log".into()]));
        assert_eq!(ids("rejected"), Ok(vec!["fix".into(), "log".into()]));
        assert_eq!(ids("unsure"), Ok(vec!["log".into(), "other".into()]));
        let bad = edge("bad", Some("eval('x')"), None);
        assert!(route_edges(&[&bad], &ConditionContext::default()).is_err());
    }
}
