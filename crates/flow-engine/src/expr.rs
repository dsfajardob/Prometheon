use std::{cmp::Ordering, collections::BTreeMap};

use flow_contracts::{ContextRef, FlowValue, NodeId, PortId, ports};
use serde_json::{Value, json};

use crate::{
    conditions::{ConditionError, MAX_CONDITION_LEN},
    flow_context::{context_ref_problem_text, parse_context_ref},
    output_checks::{answer_approval, verdict_approval},
};

/// Whitelisted top-level root identifiers permitted in safe flow expressions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExprRoot {
    Output,
    Card,
    Tag,
    Iteration,
    Context,
    Verdict,
    Approved,
    /// A value the session was given at its start (`given.<name>`).
    Given,
}

impl ExprRoot {
    #[must_use]
    fn from_ident(ident: &str) -> Option<Self> {
        match ident {
            "output" => Some(Self::Output),
            "card" => Some(Self::Card),
            "tag" => Some(Self::Tag),
            "iteration" => Some(Self::Iteration),
            "context" => Some(Self::Context),
            "verdict" => Some(Self::Verdict),
            "approved" => Some(Self::Approved),
            flow_contracts::GIVEN_ROOT => Some(Self::Given),
            _ => None,
        }
    }

    #[must_use]
    const fn as_key(self) -> &'static str {
        match self {
            Self::Output => "output",
            Self::Card => "card",
            Self::Tag => "tag",
            Self::Iteration => "iteration",
            Self::Context => "context",
            Self::Verdict => "verdict",
            Self::Approved => "approved",
            Self::Given => flow_contracts::GIVEN_ROOT,
        }
    }
}

/// Binary operators supported by the safe expression evaluator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinaryOp {
    Or,
    And,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    In,
    Contains,
}

/// Parsed AST for a whitelisted flow predicate expression.
#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Literal(Value),
    Path {
        root: ExprRoot,
        fields: Vec<String>,
    },
    /// A name of the flow context (`risk.verdict`, `round`). Only [`parse_rule`] reads one; an
    /// edge condition never holds one.
    Name(ContextRef),
    List(Vec<Expr>),
    Not(Box<Expr>),
    Binary {
        op: BinaryOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Ident(String),
    Str(String),
    Num(f64),
    Bool(bool),
    Null,
    Dot,
    Comma,
    LParen,
    RParen,
    LBracket,
    RBracket,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    Not,
    In,
    Contains,
}

fn tokenize(raw: &str) -> Result<Vec<Token>, String> {
    let chars: Vec<char> = raw.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];
        if ch.is_whitespace() {
            i += 1;
            continue;
        }

        match ch {
            '.' => {
                tokens.push(Token::Dot);
                i += 1;
            }
            ',' => {
                tokens.push(Token::Comma);
                i += 1;
            }
            '(' => {
                tokens.push(Token::LParen);
                i += 1;
            }
            ')' => {
                tokens.push(Token::RParen);
                i += 1;
            }
            '[' => {
                tokens.push(Token::LBracket);
                i += 1;
            }
            ']' => {
                tokens.push(Token::RBracket);
                i += 1;
            }
            '=' => {
                if chars.get(i + 1) == Some(&'=') {
                    tokens.push(Token::Eq);
                    i += 2;
                } else {
                    return Err("unexpected '='; use '==' for equality".to_owned());
                }
            }
            '!' => {
                if chars.get(i + 1) == Some(&'=') {
                    tokens.push(Token::Ne);
                    i += 2;
                } else {
                    tokens.push(Token::Not);
                    i += 1;
                }
            }
            '<' => {
                if chars.get(i + 1) == Some(&'=') {
                    tokens.push(Token::Le);
                    i += 2;
                } else {
                    tokens.push(Token::Lt);
                    i += 1;
                }
            }
            '>' => {
                if chars.get(i + 1) == Some(&'=') {
                    tokens.push(Token::Ge);
                    i += 2;
                } else {
                    tokens.push(Token::Gt);
                    i += 1;
                }
            }
            '&' => {
                if chars.get(i + 1) == Some(&'&') {
                    tokens.push(Token::And);
                    i += 2;
                } else {
                    return Err("unexpected '&'; use '&&' or 'and'".to_owned());
                }
            }
            '|' => {
                if chars.get(i + 1) == Some(&'|') {
                    tokens.push(Token::Or);
                    i += 2;
                } else {
                    return Err("unexpected '|'; use '||' or 'or'".to_owned());
                }
            }
            '"' | '\'' => {
                let (s, next_i) = lex_string(&chars, i, ch)?;
                tokens.push(Token::Str(s));
                i = next_i;
            }
            '-' if chars.get(i + 1).is_some_and(char::is_ascii_digit) => {
                let (num, next_i) = lex_number(&chars, i)?;
                tokens.push(Token::Num(num));
                i = next_i;
            }
            _ if ch.is_ascii_digit() => {
                let (num, next_i) = lex_number(&chars, i)?;
                tokens.push(Token::Num(num));
                i = next_i;
            }
            _ if is_ident_start(ch) => {
                let start = i;
                while i < chars.len() && is_ident_continue(chars[i]) {
                    i += 1;
                }
                let word: String = chars[start..i].iter().collect();
                tokens.push(match word.as_str() {
                    "true" => Token::Bool(true),
                    "false" => Token::Bool(false),
                    "null" => Token::Null,
                    "and" => Token::And,
                    "or" => Token::Or,
                    "not" => Token::Not,
                    "in" => Token::In,
                    "contains" => Token::Contains,
                    _ => Token::Ident(word),
                });
            }
            _ => return Err(format!("unexpected character '{ch}' at position {i}")),
        }
    }

    Ok(tokens)
}

fn is_ident_start(ch: char) -> bool {
    ch.is_ascii_alphabetic() || ch == '_'
}

fn is_ident_continue(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'
}

fn lex_string(chars: &[char], start: usize, quote: char) -> Result<(String, usize), String> {
    let mut out = String::new();
    let mut i = start + 1;
    while i < chars.len() {
        let ch = chars[i];
        if ch == quote {
            return Ok((out, i + 1));
        }
        if ch == '\\' {
            i += 1;
            let Some(&esc) = chars.get(i) else {
                return Err("unterminated escape sequence in string literal".to_owned());
            };
            match esc {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                '\\' => out.push('\\'),
                '"' => out.push('"'),
                '\'' => out.push('\''),
                other => out.push(other),
            }
            i += 1;
        } else {
            out.push(ch);
            i += 1;
        }
    }
    Err("unterminated string literal".to_owned())
}

fn lex_number(chars: &[char], start: usize) -> Result<(f64, usize), String> {
    let mut i = start;
    if chars.get(i) == Some(&'-') {
        i += 1;
    }
    let mut seen_dot = false;
    while i < chars.len() {
        let ch = chars[i];
        if ch.is_ascii_digit() {
            i += 1;
        } else if ch == '.' && !seen_dot && chars.get(i + 1).is_some_and(char::is_ascii_digit) {
            seen_dot = true;
            i += 1;
        } else {
            break;
        }
    }
    let slice: String = chars[start..i].iter().collect();
    let num = slice
        .parse::<f64>()
        .map_err(|err| format!("invalid number '{slice}': {err}"))?;
    if !num.is_finite() {
        return Err(format!("non-finite number '{slice}'"));
    }
    Ok((num, i))
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
    /// A break rule: every dotted name is one name of the flow context.
    rule: bool,
}

impl Parser<'_> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<&Token> {
        let tok = self.tokens.get(self.pos);
        if tok.is_some() {
            self.pos += 1;
        }
        tok
    }

    fn parse_or(&mut self) -> Result<Expr, String> {
        let mut expr = self.parse_and()?;
        while matches!(self.peek(), Some(Token::Or)) {
            self.next();
            let right = self.parse_and()?;
            expr = Expr::Binary {
                op: BinaryOp::Or,
                left: Box::new(expr),
                right: Box::new(right),
            };
        }
        Ok(expr)
    }

    fn parse_and(&mut self) -> Result<Expr, String> {
        let mut expr = self.parse_not()?;
        while matches!(self.peek(), Some(Token::And)) {
            self.next();
            let right = self.parse_not()?;
            expr = Expr::Binary {
                op: BinaryOp::And,
                left: Box::new(expr),
                right: Box::new(right),
            };
        }
        Ok(expr)
    }

    fn parse_not(&mut self) -> Result<Expr, String> {
        if matches!(self.peek(), Some(Token::Not)) {
            self.next();
            let inner = self.parse_not()?;
            return Ok(Expr::Not(Box::new(inner)));
        }
        self.parse_comparison()
    }

    fn parse_comparison(&mut self) -> Result<Expr, String> {
        let left = self.parse_primary()?;
        let op = match self.peek() {
            Some(Token::Eq) => Some(BinaryOp::Eq),
            Some(Token::Ne) => Some(BinaryOp::Ne),
            Some(Token::Lt) => Some(BinaryOp::Lt),
            Some(Token::Le) => Some(BinaryOp::Le),
            Some(Token::Gt) => Some(BinaryOp::Gt),
            Some(Token::Ge) => Some(BinaryOp::Ge),
            Some(Token::In) => Some(BinaryOp::In),
            Some(Token::Contains) => Some(BinaryOp::Contains),
            Some(
                Token::Ident(_)
                | Token::Str(_)
                | Token::Num(_)
                | Token::Bool(_)
                | Token::Null
                | Token::Dot
                | Token::Comma
                | Token::LParen
                | Token::RParen
                | Token::LBracket
                | Token::RBracket
                | Token::And
                | Token::Or
                | Token::Not,
            )
            | None => None,
        };
        let Some(op) = op else {
            return Ok(left);
        };
        self.next();
        let right = self.parse_primary()?;
        Ok(Expr::Binary {
            op,
            left: Box::new(left),
            right: Box::new(right),
        })
    }

    fn parse_primary(&mut self) -> Result<Expr, String> {
        let Some(tok) = self.next().cloned() else {
            return Err("unexpected end of expression".to_owned());
        };
        match tok {
            Token::Str(s) => Ok(Expr::Literal(Value::String(s))),
            Token::Num(n) => {
                let value = serde_json::Number::from_f64(n)
                    .map(Value::Number)
                    .ok_or_else(|| format!("non-finite number {n}"))?;
                Ok(Expr::Literal(value))
            }
            Token::Bool(b) => Ok(Expr::Literal(Value::Bool(b))),
            Token::Null => Ok(Expr::Literal(Value::Null)),
            Token::LParen => {
                let inner = self.parse_or()?;
                if !matches!(self.next(), Some(Token::RParen)) {
                    return Err("expected ')'".to_owned());
                }
                Ok(inner)
            }
            Token::LBracket => self.parse_list(),
            Token::Ident(name) if self.rule => self.parse_name(name),
            Token::Ident(name) => {
                let Some(root) = ExprRoot::from_ident(&name) else {
                    return Err(format!(
                        "unknown identifier '{name}'; allowed roots are output, card, tag, iteration, context, verdict, approved, given"
                    ));
                };
                let mut fields = Vec::new();
                while matches!(self.peek(), Some(Token::Dot)) {
                    self.next();
                    fields.push(self.parse_field_segment()?);
                }
                Ok(Expr::Path { root, fields })
            }
            Token::Dot
            | Token::Comma
            | Token::RParen
            | Token::RBracket
            | Token::Eq
            | Token::Ne
            | Token::Lt
            | Token::Le
            | Token::Gt
            | Token::Ge
            | Token::And
            | Token::Or
            | Token::Not
            | Token::In
            | Token::Contains => Err(format!("unexpected token {tok:?} in expression")),
        }
    }

    /// A dotted name of the flow context, read whole by [`parse_context_ref`].
    fn parse_name(&mut self, head: String) -> Result<Expr, String> {
        let mut text = head;
        while matches!(self.peek(), Some(Token::Dot)) {
            self.next();
            text.push('.');
            text.push_str(&self.parse_field_segment()?);
        }
        parse_context_ref(&text)
            .map(Expr::Name)
            .map_err(|problem| context_ref_problem_text(&problem, &text))
    }

    fn parse_field_segment(&mut self) -> Result<String, String> {
        let Some(tok) = self.next().cloned() else {
            return Err("expected field name after '.'".to_owned());
        };
        match tok {
            Token::Ident(name) => Ok(name),
            Token::In => Ok("in".to_owned()),
            Token::Contains => Ok("contains".to_owned()),
            Token::And => Ok("and".to_owned()),
            Token::Or => Ok("or".to_owned()),
            Token::Not => Ok("not".to_owned()),
            Token::Null => Ok("null".to_owned()),
            Token::Bool(b) => Ok(b.to_string()),
            Token::Num(n) => Ok(n.to_string()),
            Token::Str(_)
            | Token::Dot
            | Token::Comma
            | Token::LParen
            | Token::RParen
            | Token::LBracket
            | Token::RBracket
            | Token::Eq
            | Token::Ne
            | Token::Lt
            | Token::Le
            | Token::Gt
            | Token::Ge => Err(format!("expected field name after '.', found {tok:?}")),
        }
    }

    fn parse_list(&mut self) -> Result<Expr, String> {
        let mut items = Vec::new();
        if matches!(self.peek(), Some(Token::RBracket)) {
            self.next();
            return Ok(Expr::List(items));
        }
        loop {
            items.push(self.parse_or()?);
            match self.peek() {
                Some(Token::Comma) => {
                    self.next();
                    if matches!(self.peek(), Some(Token::RBracket)) {
                        self.next();
                        break;
                    }
                }
                Some(Token::RBracket) => {
                    self.next();
                    break;
                }
                Some(
                    Token::Ident(_)
                    | Token::Str(_)
                    | Token::Num(_)
                    | Token::Bool(_)
                    | Token::Null
                    | Token::Dot
                    | Token::LParen
                    | Token::RParen
                    | Token::LBracket
                    | Token::Eq
                    | Token::Ne
                    | Token::Lt
                    | Token::Le
                    | Token::Gt
                    | Token::Ge
                    | Token::And
                    | Token::Or
                    | Token::Not
                    | Token::In
                    | Token::Contains,
                )
                | None => {
                    return Err("expected ',' or ']' in list".to_owned());
                }
            }
        }
        Ok(Expr::List(items))
    }
}

/// Parses a whitelisted predicate expression string into a safe [`Expr`] AST.
pub fn parse_expr(raw: &str) -> Result<Expr, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("empty expression".to_owned());
    }
    parse_tokens(trimmed, false)
}

fn parse_tokens(trimmed: &str, rule: bool) -> Result<Expr, String> {
    let tokens = tokenize(trimmed)?;
    let mut parser = Parser {
        tokens: &tokens,
        pos: 0,
        rule,
    };
    let expr = parser.parse_or()?;
    if let Some(trailing) = parser.peek() {
        return Err(format!("unexpected trailing token {trailing:?}"));
    }
    Ok(expr)
}

/// Reads a break rule (ROUND-02B): the grammar of [`parse_expr`], where every dotted name is one
/// name of the flow context ([`parse_context_ref`]) and the roots of an edge condition mean
/// nothing. Bounded as a condition is ([`MAX_CONDITION_LEN`]).
///
/// # Errors
/// An empty or too long rule, or the sentence of its first problem.
pub fn parse_rule(raw: &str) -> Result<Expr, ConditionError> {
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
    parse_tokens(trimmed, true).map_err(|message| ConditionError::Syntax { message })
}

/// Every name of the flow context `expr` reads, in the order written.
#[must_use]
pub fn rule_names(expr: &Expr) -> Vec<&ContextRef> {
    fn walk<'a>(expr: &'a Expr, out: &mut Vec<&'a ContextRef>) {
        match expr {
            Expr::Name(name) => out.push(name),
            Expr::Literal(_) | Expr::Path { .. } => {}
            Expr::List(items) => items.iter().for_each(|item| walk(item, out)),
            Expr::Not(inner) => walk(inner, out),
            Expr::Binary { left, right, .. } => {
                walk(left, out);
                walk(right, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(expr, &mut out);
    out
}

/// Evaluates a parsed [`Expr`] against a JSON context object.
#[must_use]
pub fn eval_expr(expr: &Expr, ctx: &Value) -> bool {
    is_truthy(&eval_value(expr, ctx))
}

/// Parses and evaluates a predicate expression string against `ctx`.
pub fn eval_when(raw: &str, ctx: &Value) -> Result<bool, String> {
    let expr = parse_expr(raw)?;
    Ok(eval_expr(&expr, ctx))
}

fn eval_value(expr: &Expr, ctx: &Value) -> Value {
    match expr {
        Expr::Literal(val) => val.clone(),
        Expr::Path { root, fields } => lookup_path(ctx, *root, fields).clone(),
        // A rule's names are given their values before it is evaluated (`break_rules`).
        Expr::Name(_) => Value::Null,
        Expr::List(items) => Value::Array(items.iter().map(|item| eval_value(item, ctx)).collect()),
        Expr::Not(inner) => Value::Bool(!is_truthy(&eval_value(inner, ctx))),
        Expr::Binary { op, left, right } => eval_binary(*op, left, right, ctx),
    }
}

fn eval_binary(op: BinaryOp, left: &Expr, right: &Expr, ctx: &Value) -> Value {
    if matches!(op, BinaryOp::Eq | BinaryOp::Ne)
        && let Some(want) = approval_test(left, right)
    {
        let holds = ctx
            .get(ExprRoot::Approved.as_key())
            .and_then(Value::as_bool)
            == Some(want);
        return Value::Bool(holds == (op == BinaryOp::Eq));
    }
    match op {
        BinaryOp::Or => {
            if is_truthy(&eval_value(left, ctx)) {
                Value::Bool(true)
            } else {
                Value::Bool(is_truthy(&eval_value(right, ctx)))
            }
        }
        BinaryOp::And => {
            if !is_truthy(&eval_value(left, ctx)) {
                Value::Bool(false)
            } else {
                Value::Bool(is_truthy(&eval_value(right, ctx)))
            }
        }
        BinaryOp::Eq => Value::Bool(values_equal(
            &eval_value(left, ctx),
            &eval_value(right, ctx),
        )),
        BinaryOp::Ne => Value::Bool(!values_equal(
            &eval_value(left, ctx),
            &eval_value(right, ctx),
        )),
        BinaryOp::Lt => Value::Bool(matches!(
            compare_ord(&eval_value(left, ctx), &eval_value(right, ctx)),
            Some(Ordering::Less)
        )),
        BinaryOp::Le => Value::Bool(matches!(
            compare_ord(&eval_value(left, ctx), &eval_value(right, ctx)),
            Some(Ordering::Less | Ordering::Equal)
        )),
        BinaryOp::Gt => Value::Bool(matches!(
            compare_ord(&eval_value(left, ctx), &eval_value(right, ctx)),
            Some(Ordering::Greater)
        )),
        BinaryOp::Ge => Value::Bool(matches!(
            compare_ord(&eval_value(left, ctx), &eval_value(right, ctx)),
            Some(Ordering::Greater | Ordering::Equal)
        )),
        BinaryOp::In => Value::Bool(eval_in(&eval_value(left, ctx), &eval_value(right, ctx))),
        BinaryOp::Contains => Value::Bool(eval_in(&eval_value(right, ctx), &eval_value(left, ctx))),
    }
}

/// What a comparison asks of the answer's approval, in either order of the operands:
/// `approved == true|false`, or `verdict == '<word>'` whose word is itself a verdict
/// (`'approved'`, `'rejected'`, ...) as [`verdict_approval`] reads it. Both are answered from
/// the context's `approved`, the one reading of a verdict; `None` is any other comparison.
fn approval_test(left: &Expr, right: &Expr) -> Option<bool> {
    let read = |path: &Expr, literal: &Expr| {
        if let (Expr::Path { root, fields }, Expr::Literal(value)) = (path, literal)
            && fields.is_empty()
        {
            return match (root, value) {
                (ExprRoot::Approved, Value::Bool(b)) => Some(*b),
                (ExprRoot::Verdict, Value::String(word)) => {
                    verdict_approval(&FlowValue::Text(word.clone()))
                }
                (_, _) => None,
            };
        }
        None
    };
    read(left, right).or_else(|| read(right, left))
}

/// Which branches of a group take their value although none of their conditions held (`whens`;
/// `None` or blank for a branch with no condition, or one with nothing to hand on). Only a group
/// with no default (`any_default`) and no condition that held (`any_held`), whose every
/// condition asks the answer's approval ([`approval_test`]) and that asks both answers takes
/// one: its false branches, as an answer that cannot be read is never an approval. Any other
/// group takes none.
#[must_use]
pub(crate) fn unread_approval_branches(
    whens: &[Option<&str>],
    any_held: bool,
    any_default: bool,
) -> Vec<bool> {
    if any_held || any_default {
        return vec![false; whens.len()];
    }
    let read = |raw: &str| match parse_expr(raw) {
        Ok(Expr::Binary {
            op: BinaryOp::Eq,
            left,
            right,
        }) => approval_test(&left, &right),
        Ok(_) | Err(_) => None,
    };
    let reads: Vec<Option<Option<bool>>> = (whens.iter())
        .map(|w| w.map(str::trim).filter(|w| !w.is_empty()).map(read))
        .collect();
    let asked: Vec<Option<bool>> = reads.iter().flatten().copied().collect();
    let pair = asked.iter().all(Option::is_some)
        && asked.contains(&Some(true))
        && asked.contains(&Some(false));
    reads
        .iter()
        .map(|r| pair && *r == Some(Some(false)))
        .collect()
}

fn lookup_path<'a>(ctx: &'a Value, root: ExprRoot, fields: &[String]) -> &'a Value {
    let mut cur = ctx.get(root.as_key()).unwrap_or(&Value::Null);
    for field in fields {
        cur = match cur {
            Value::Object(map) => map.get(field).unwrap_or(&Value::Null),
            Value::Array(arr) => field
                .parse::<usize>()
                .ok()
                .and_then(|idx| arr.get(idx))
                .unwrap_or(&Value::Null),
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => &Value::Null,
        };
    }
    cur
}

fn is_truthy(val: &Value) -> bool {
    match val {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Value::String(s) => !s.is_empty(),
        Value::Array(arr) => !arr.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

fn values_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Number(x), Value::Number(y)) => {
            if let (Some(ix), Some(iy)) = (x.as_i64(), y.as_i64()) {
                ix == iy
            } else if let (Some(ux), Some(uy)) = (x.as_u64(), y.as_u64()) {
                ux == uy
            } else {
                x.as_f64().zip(y.as_f64()).is_some_and(|(fx, fy)| fx == fy)
            }
        }
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y.iter()).all(|(l, r)| values_equal(l, r))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).is_some_and(|rv| values_equal(v, rv)))
        }
        (
            Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::String(_)
            | Value::Array(_)
            | Value::Object(_),
            _,
        ) => false,
    }
}

fn compare_ord(a: &Value, b: &Value) -> Option<Ordering> {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            let (fx, fy) = x.as_f64().zip(y.as_f64())?;
            fx.partial_cmp(&fy)
        }
        (Value::String(x), Value::String(y)) => Some(x.cmp(y)),
        (
            Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::String(_)
            | Value::Array(_)
            | Value::Object(_),
            _,
        ) => None,
    }
}

fn eval_in(needle: &Value, haystack: &Value) -> bool {
    match haystack {
        Value::Array(items) => items.iter().any(|item| values_equal(needle, item)),
        Value::String(text) => needle.as_str().is_some_and(|sub| text.contains(sub)),
        Value::Object(map) => needle.as_str().is_some_and(|key| map.contains_key(key)),
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}

/// Converts a [`FlowValue`] into a JSON representation suitable for predicate evaluation.
#[must_use]
pub(crate) fn flow_value_to_json(value: &FlowValue) -> Value {
    match value {
        FlowValue::Text(s) => Value::String(s.clone()),
        FlowValue::Json(v) => v.clone(),
        FlowValue::Asset(handle) => serde_json::to_value(handle).unwrap_or(Value::Null),
        FlowValue::Workspace(snap) => serde_json::to_value(snap).unwrap_or(Value::Null),
        FlowValue::Skip => Value::Null,
    }
}

fn lookup_dotted<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    let mut cur = root;
    for seg in path.split('.').filter(|s| !s.is_empty()) {
        cur = match cur {
            Value::Object(map) => map.get(seg)?,
            Value::Array(arr) => arr.get(seg.parse::<usize>().ok()?)?,
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => return None,
        };
    }
    Some(cur)
}

fn find_aux_json(outputs: &BTreeMap<PortId, FlowValue>) -> Option<Value> {
    if let Some(res) = outputs.get(&PortId::from(ports::HARNESS_OUT_RESULT))
        && !res.is_skip()
    {
        return Some(flow_value_to_json(res));
    }
    if let Some(fb) = outputs.get(&PortId::from(ports::LOOP_FEEDBACK))
        && !fb.is_skip()
    {
        return Some(flow_value_to_json(fb));
    }
    for val in outputs.values() {
        if matches!(val, FlowValue::Json(_)) {
            return Some(flow_value_to_json(val));
        }
    }
    if let Some(txt) = outputs.get(&PortId::from(ports::HARNESS_OUT_TEXT))
        && !txt.is_skip()
    {
        return Some(flow_value_to_json(txt));
    }
    None
}

/// Builds the standard evaluation JSON context (`output`, `tag`, `verdict`, `card`, `iteration`,
/// `context`, `approved`) from a primary [`FlowValue`] and optional sibling port outputs.
/// `approved` is [`answer_approval`] of the node's `text` and `result` ports, else of the
/// primary value; `null` when neither can be read.
#[must_use]
pub(crate) fn build_eval_context(
    primary: &FlowValue,
    all_outputs: Option<&BTreeMap<PortId, FlowValue>>,
    route_field: Option<&str>,
    iteration: u32,
    node_id: Option<&NodeId>,
) -> Value {
    let primary_json = flow_value_to_json(primary);
    let effective_json = if matches!(primary, FlowValue::Json(_) | FlowValue::Text(_)) {
        primary_json
    } else if let Some(aux) = all_outputs.and_then(find_aux_json) {
        aux
    } else {
        primary_json
    };

    let route_val = route_field
        .map(str::trim)
        .filter(|field| !field.is_empty())
        .and_then(|field| lookup_dotted(&effective_json, field))
        .cloned()
        .filter(|val| !val.is_null());

    let extracted_tag = effective_json
        .get("tag")
        .cloned()
        .filter(|v| !v.is_null())
        .or_else(|| route_val.clone())
        .or_else(|| {
            if effective_json.is_string() {
                Some(effective_json.clone())
            } else {
                None
            }
        })
        .unwrap_or(Value::Null);

    let extracted_verdict = effective_json
        .get("verdict")
        .cloned()
        .filter(|v| !v.is_null())
        .or(route_val)
        .or_else(|| {
            if effective_json.is_string() {
                Some(effective_json.clone())
            } else {
                None
            }
        })
        .unwrap_or(Value::Null);

    let card = effective_json
        .get("card")
        .cloned()
        .filter(|v| !v.is_null())
        .or_else(|| {
            if effective_json.is_object() {
                Some(effective_json.clone())
            } else {
                None
            }
        })
        .unwrap_or(Value::Null);

    let context = effective_json
        .get("context")
        .cloned()
        .filter(|v| !v.is_null())
        .unwrap_or_else(|| {
            json!({
                "iteration": iteration,
                "node_id": node_id.map_or("", NodeId::as_str),
            })
        });

    let port = |id: &str| all_outputs.and_then(|outputs| outputs.get(&PortId::from(id)));
    let approved = answer_approval(
        port(ports::HARNESS_OUT_TEXT),
        port(ports::HARNESS_OUT_RESULT),
    )
    .or_else(|| answer_approval(Some(primary), None));

    json!({
        "output": effective_json,
        "tag": extracted_tag,
        "verdict": extracted_verdict,
        "card": card,
        "iteration": iteration,
        "context": context,
        "approved": approved,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn parses_and_evaluates_whitelisted_roots_and_operators() -> Result<(), String> {
        let ctx = json!({
            "output": { "verdict": "approved", "score": 95, "tags": ["fast", "clean"], "summary": "all tests passed" },
            "card": { "size": "M" },
            "tag": "needs_fix",
            "iteration": 2,
            "context": { "ready": true },
            "verdict": "approved",
            "approved": true,
        });

        assert!(eval_when("output.verdict == \"approved\"", &ctx)?);
        assert!(eval_when("tag == 'needs_fix'", &ctx)?);
        assert!(eval_when("iteration >= 2 && iteration < 5", &ctx)?);
        assert!(eval_when("card.size in ['S', 'M']", &ctx)?);
        assert!(eval_when("context.ready == true", &ctx)?);
        assert!(eval_when("verdict == 'approved'", &ctx)?);
        assert!(eval_when("output.tags contains 'clean'", &ctx)?);
        assert!(eval_when("output.summary contains 'passed'", &ctx)?);
        assert!(eval_when("'tests' in output.summary", &ctx)?);
        assert!(eval_when("!(tag == 'done') and not (iteration < 2)", &ctx)?);
        assert!(eval_when("output.score > 90 || false", &ctx)?);
        assert!(eval_when("output.missing == null", &ctx)?);
        assert!(eval_when("output.missing != 'foo'", &ctx)?);
        assert!(!eval_when("output.missing", &ctx)?);
        assert!(!eval_when("output.missing < 5", &ctx)?);
        Ok(())
    }

    #[test]
    fn a_verdict_is_read_as_approved_is_and_an_unread_approval_pair_takes_its_false_branch()
    -> Result<(), String> {
        let text = |s: &str| {
            let port = PortId::from(ports::HARNESS_OUT_TEXT);
            BTreeMap::from([(port, FlowValue::Text(s.to_owned()))])
        };
        // (the answer's ports, what it reads as): approved, rejected, unreadable, missing.
        for (outputs, read) in [
            (text("Approved\nAll 12 tests pass"), Some(true)),
            (text("rejected\nThe login test fails"), Some(false)),
            (text("Ok, but the tests fail"), None),
            (text("Looks fine to me"), None),
            (BTreeMap::new(), None),
        ] {
            let primary = outputs.values().next().cloned().unwrap_or(FlowValue::Skip);
            let ctx = build_eval_context(&primary, Some(&outputs), None, 1, None);
            for (raw, want) in [
                ("approved == true", read == Some(true)),
                ("verdict == 'approved'", read == Some(true)),
                ("'approved' == verdict", read == Some(true)),
                ("verdict == \"rejected\"", read == Some(false)),
                ("approved == false", read == Some(false)),
                ("verdict != 'approved'", read != Some(true)),
            ] {
                assert_eq!(eval_when(raw, &ctx)?, want, "{raw} on {outputs:?}");
            }
        }
        for (whens, want) in [
            (
                &[Some("approved == true"), Some("approved == false")][..],
                &[false, true][..],
            ),
            (
                &[
                    Some("verdict == 'rejected'"),
                    None,
                    Some("verdict == 'approved'"),
                ],
                &[true, false, false],
            ),
            (&[Some("approved == true")], &[false]),
            (
                &[Some("approved == true"), Some("tag == 'x'")],
                &[false, false],
            ),
            (
                &[Some("verdict == 'needs_fix'"), Some("approved == false")],
                &[false, false],
            ),
        ] {
            assert_eq!(
                unread_approval_branches(whens, false, false),
                want,
                "{whens:?}"
            );
        }
        Ok(())
    }

    /// Of two edges on the way a session was given, the one its `given.way` names is taken: the
    /// values sit beside the output's roots under `given`.
    #[test]
    fn an_edge_condition_on_a_given_value_picks_its_branch() -> Result<(), String> {
        let mut ctx = build_eval_context(&FlowValue::Text("done".to_owned()), None, None, 1, None);
        ctx[flow_contracts::GIVEN_ROOT] = json!({ "way": "picture" });
        let whens = [
            "given.way == 'template'",
            "given.way == 'picture' and output == 'done'",
        ];
        let taken: Vec<bool> = (whens.iter())
            .map(|w| eval_when(w, &ctx))
            .collect::<Result<_, _>>()?;
        assert_eq!(taken, [false, true]);
        assert!(!eval_when("given.size == 'large'", &ctx)?);
        Ok(())
    }

    #[test]
    fn rejects_unknown_roots_and_malformed_syntax() {
        assert!(parse_expr("env.SECRET == 'x'").is_err());
        assert!(parse_expr("process.exit").is_err());
        assert!(parse_expr("foo == 1").is_err());
        assert!(parse_expr("").is_err());
        assert!(parse_expr("output.a = 1").is_err());
        assert!(parse_expr("output.a == 'unterminated").is_err());
        assert!(parse_expr("(output.a == 1").is_err());
    }
}
