//! Whitelisted step-transition conditions (`FlowEdge::when`).
//!
//! A condition is parsed into the safe [`Expr`] AST of [`crate::expr`] after a typed lexical
//! pass that names the first unknown identifier or operator. Nothing is ever evaluated as code:
//! there is no `eval`, no shell and no regular expression built from user text.

use crate::expr::{Expr, parse_expr};

/// The longest condition accepted, in characters. Bounds parser recursion and work.
pub const MAX_CONDITION_LEN: usize = 512;

/// The names a condition may start a path with.
pub const CONDITION_ROOTS: [&str; 8] = [
    "output",
    "card",
    "tag",
    "iteration",
    "context",
    "verdict",
    "approved",
    flow_contracts::GIVEN_ROOT,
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
    use serde_json::json;

    use super::*;
    use crate::expr::eval_expr;

    #[test]
    fn parses_whitelisted_conditions_and_refuses_the_rest() {
        let ctx = json!({
            "output": {"verdict": "approved", "score": 0.9, "files": ["a.rs"]},
            "card": {"title": "Login", "tags": ["auth"]},
            "tag": "fast",
            "iteration": 2,
            "context": {"node_id": "qa"},
            "verdict": "approved",
            "approved": true,
            "given": {"way": "all"},
        });
        for (raw, want) in [
            ("output.score >= 0.8 && verdict == 'approved'", true),
            ("iteration < 2 or tag == \"slow\"", false),
            (
                "'auth' in card.tags and not (context.node_id != 'qa')",
                true,
            ),
            ("output.files contains 'a.rs'", true),
            ("iteration >= -1", true),
            ("given.way == 'picture' or given.way == 'all'", true),
            ("given.size == 'large'", false),
        ] {
            let expr = parse_condition(raw).map_err(|e| e.to_string());
            assert_eq!(expr.map(|e| eval_expr(&e, &ctx)), Ok(want), "{raw}");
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
            ("givens.way == 'all'", name("givens")),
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
}
