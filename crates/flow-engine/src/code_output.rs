//! Pure stdout reader, JSON parser & shape validator for `NodeKind::Code` outputs.
//!
//! [`parse_code_output`] reads a stdout that is exactly one JSON document. [`parse_code_stdout`]
//! reads that too, and otherwise the program's lines ([`read_code_stdout`]): a JSON object, a
//! loose object as Python or JavaScript print it, or `key: value` for a field the node declares;
//! any other line is a log line, never an error.

use std::borrow::Cow;
use std::collections::BTreeMap;

use flow_contracts::{
    FlowValue, OutputKind,
    projects_agents::{DataFieldDef, DataFieldType},
};
use serde::Deserialize;
use serde_json::{Map, Number, Value, json};

use crate::{mask_json_text, mask_secrets, output_checks::data_field_findings};

/// Normalized output parsed from a `NodeKind::Code` stdout JSON document.
#[derive(Clone, Debug, PartialEq)]
pub struct ParsedCodeOutput {
    pub value: FlowValue,
    pub json: Value,
    pub brief: Option<String>,
}

/// What a program that printed nothing readable is told.
pub const NO_VALUES_PRINTED: &str = "The program printed no values";

/// Parses exactly one JSON document from `stdout`, validates/normalizes its shape for
/// `expected_kind`, and extracts optional `brief`.
pub fn parse_code_output(
    stdout: &str,
    expected_kind: OutputKind,
) -> Result<ParsedCodeOutput, String> {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return Err("Code node produced empty stdout; expected one JSON document.".to_owned());
    }

    let mut de = serde_json::Deserializer::from_str(trimmed);
    let raw = Value::deserialize(&mut de)
        .map_err(|err| format!("Code node stdout is not valid JSON: {err}"))?;
    de.end()
        .map_err(|err| format!("Code node stdout contains trailing extra content: {err}"))?;
    shape_code_output(raw, expected_kind)
}

/// What a program printed ([`read_code_stdout`]), shaped for `expected_kind` as
/// [`parse_code_output`] shapes one document, then, for `Data` with declared `fields`, checked
/// against them: a missing required field or a wrong type fails, naming the field
/// (`Required field 'step' is missing.`). Fields beyond the list are kept. A `key: value` line of
/// a `text` field keeps the text printed (`zip: 90210` is `"90210"`), without one pair of quotes
/// around it. `stdout` is read as it is given: mask it first ([`mask_code_stdout`]).
///
/// # Errors
/// [`NO_VALUES_PRINTED`], a shape problem, or the field findings joined by a space.
pub fn parse_code_stdout(
    stdout: &str,
    expected_kind: OutputKind,
    fields: Option<&[DataFieldDef]>,
) -> Result<ParsedCodeOutput, String> {
    let fields = fields.filter(|_| expected_kind == OutputKind::Data);
    let declared: Vec<&str> = (fields.into_iter().flatten())
        .map(|f| f.name.as_str())
        .collect();
    let text_fields: Vec<&str> = (fields.into_iter().flatten())
        .filter(|f| f.field_type == DataFieldType::Text)
        .map(|f| f.name.as_str())
        .collect();
    let raw = read_printed(stdout, &declared, &text_fields)?;
    let parsed = shape_code_output(raw.clone(), expected_kind)?;
    if let Some(fields) = fields.filter(|f| !f.is_empty()) {
        let findings = data_field_findings(fields, &raw);
        if !findings.is_empty() {
            let messages: Vec<&str> = findings.iter().map(|f| f.message.as_str()).collect();
            return Err(messages.join(" "));
        }
    }
    Ok(parsed)
}

/// The values a program printed. A stdout that is, as a whole, one JSON document is that
/// document, as before. Otherwise what gives values is merged into one object, a key printed
/// again replacing the earlier value (shallow, lists do not pile up): an object printed over
/// several lines (a line that is only `{` up to the line that is only `}` at the same indent,
/// read as one object and never line by line, as `console.log` and `json.dumps(indent=2)` print
/// it), and each other line that gives values ([`read_code_line`]). `declared` are the field
/// names the node declares. One byte order mark at the start is left out.
///
/// # Errors
/// [`NO_VALUES_PRINTED`] when nothing gave a key.
pub fn read_code_stdout(stdout: &str, declared: &[&str]) -> Result<Value, String> {
    read_printed(stdout, declared, &[])
}

/// [`read_code_stdout`], a `key: value` line of a field in `text_fields` keeping its text.
fn read_printed(stdout: &str, declared: &[&str], text_fields: &[&str]) -> Result<Value, String> {
    let stdout = without_bom(stdout);
    let mut de = serde_json::Deserializer::from_str(stdout.trim());
    if let Ok(whole) = Value::deserialize(&mut de)
        && de.end().is_ok()
    {
        return Ok(whole);
    }
    let lines: Vec<&str> = stdout.lines().collect();
    let ends = block_ends(&lines);
    let mut merged = Map::new();
    let mut at = 0;
    while let Some(line) = lines.get(at) {
        if let Some(&Some(end)) = ends.get(at) {
            let block = lines.get(at..=end).unwrap_or_default().join("\n");
            merged.extend(read_object(&block).into_iter().flatten());
            at = end + 1;
            continue;
        }
        merged.extend(read_line(line, declared, text_fields).into_iter().flatten());
        at += 1;
    }
    if merged.is_empty() {
        return Err(NO_VALUES_PRINTED.to_owned());
    }
    Ok(Value::Object(merged))
}

/// `text` without one byte order mark at its start.
fn without_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

/// The white space at the start of `line`.
fn indent_of(line: &str) -> &str {
    line.get(..line.len() - line.trim_start().len())
        .unwrap_or_default()
}

/// For each line that is only `{`: the first line after it that is only `}` at the same indent.
fn block_ends(lines: &[&str]) -> Vec<Option<usize>> {
    let mut next_close: BTreeMap<&str, usize> = BTreeMap::new();
    let mut ends = vec![None; lines.len()];
    for (at, line) in lines.iter().enumerate().rev() {
        match line.trim() {
            "{" => {
                if let Some(end) = ends.get_mut(at) {
                    *end = next_close.get(indent_of(line)).copied();
                }
            }
            "}" => {
                next_close.insert(indent_of(line), at);
            }
            _ => {}
        }
    }
    ends
}

/// The object `text` is as a whole: JSON, else loose ([`read_code_line`]).
fn read_object(text: &str) -> Option<Map<String, Value>> {
    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(text) {
        return Some(map);
    }
    match Loose::read(text) {
        Some(Value::Object(map)) => Some(map),
        Some(_) | None => None,
    }
}

/// The values of one printed line, the first that reads: a JSON object; a loose object (single
/// quotes, `True` / `False` / `None`, bare word keys, a trailing comma, nested the same way);
/// `key: value` or `key = value` when `key` is in `declared`, the value read as JSON, else as a
/// loose value (`True`, `['a', 'b']`, `'pikachu'`), else as the text. `None` is a log line.
#[must_use]
pub fn read_code_line(line: &str, declared: &[&str]) -> Option<Map<String, Value>> {
    read_line(line, declared, &[])
}

/// [`read_code_line`], the value of a field in `text_fields` kept as the text printed.
fn read_line(line: &str, declared: &[&str], text_fields: &[&str]) -> Option<Map<String, Value>> {
    let line = without_bom(line).trim();
    if line.starts_with('{') {
        return read_object(line);
    }
    let sep = line.find([':', '='])?;
    let key = unquoted(line.get(..sep)?.trim());
    if !declared.contains(&key) {
        return None;
    }
    let text = line.get(sep + 1..)?.trim();
    let value = if text_fields.contains(&key) {
        Value::String(unquoted(text).to_owned())
    } else {
        (serde_json::from_str::<Value>(text).ok())
            .or_else(|| Loose::read(text))
            .unwrap_or_else(|| Value::String(text.to_owned()))
    };
    Some(Map::from_iter([(key.to_owned(), value)]))
}

/// `text` without one pair of matching quotes around it.
fn unquoted(text: &str) -> &str {
    ['"', '\'']
        .iter()
        .find_map(|q| text.strip_prefix(*q)?.strip_suffix(*q))
        .unwrap_or(text)
}

/// A program's stdout with each key-shaped value replaced by the mark: the whole of it as a JSON
/// answer is masked ([`mask_json_text`]) when it is one JSON document; else as one text, so a
/// private key printed over several lines goes whole, then each line that is a JSON object and
/// held a key is masked again as JSON, so it still reads.
#[must_use]
pub fn mask_code_stdout(raw: &str) -> Cow<'_, str> {
    if serde_json::from_str::<Value>(without_bom(raw).trim()).is_ok() {
        return mask_json_text(raw);
    }
    let Cow::Owned(whole) = mask_secrets(raw) else {
        return Cow::Borrowed(raw);
    };
    // The mark keeps each line break, so line `n` of both is the same line; else keep the text.
    if raw.matches('\n').count() != whole.matches('\n').count() {
        return Cow::Owned(whole);
    }
    let mut out = String::with_capacity(whole.len());
    for (piece, masked) in raw.split_inclusive('\n').zip(whole.split_inclusive('\n')) {
        let line = piece.trim_end_matches(['\n', '\r']);
        let is_object = || {
            without_bom(line).trim_start().starts_with('{')
                && matches!(serde_json::from_str::<Value>(line), Ok(Value::Object(_)))
        };
        let again = (piece != masked && is_object()).then(|| mask_json_text(line));
        match again {
            Some(Cow::Owned(again)) => {
                out.push_str(&again);
                out.push_str(piece.get(line.len()..).unwrap_or_default());
            }
            Some(Cow::Borrowed(_)) | None => out.push_str(masked),
        }
    }
    Cow::Owned(out)
}

/// The deepest a loose value nests.
const LOOSE_DEPTH_MAX: usize = 64;

/// A reader of one loose value: what Python's `print(dict)` and JavaScript's `console.log` show.
struct Loose {
    chars: Vec<char>,
    at: usize,
    depth: usize,
}

impl Loose {
    /// The value `text` holds as a whole; `None` when it is not one.
    fn read(text: &str) -> Option<Value> {
        let mut reader = Self {
            chars: text.chars().collect(),
            at: 0,
            depth: 0,
        };
        let value = reader.value()?;
        reader.space();
        (reader.at == reader.chars.len()).then_some(value)
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.at += 1;
        Some(c)
    }

    fn eat(&mut self, c: char) -> bool {
        self.space();
        let hit = self.peek() == Some(c);
        if hit {
            self.at += 1;
        }
        hit
    }

    fn space(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.at += 1;
        }
    }

    fn value(&mut self) -> Option<Value> {
        self.space();
        match self.peek()? {
            '{' => self.nested(Self::object),
            '[' => self.nested(|r| r.list(']')),
            '(' => self.nested(|r| r.list(')')),
            '\'' | '"' => self.string().map(Value::String),
            c if c == '-' || c == '+' || c == '.' || c.is_ascii_digit() => self.number(),
            _ => match self.word()?.as_str() {
                "True" | "true" => Some(Value::Bool(true)),
                "False" | "false" => Some(Value::Bool(false)),
                "None" | "null" | "undefined" => Some(Value::Null),
                _ => None,
            },
        }
    }

    fn nested(&mut self, read: impl FnOnce(&mut Self) -> Option<Value>) -> Option<Value> {
        if self.depth >= LOOSE_DEPTH_MAX {
            return None;
        }
        self.depth += 1;
        self.at += 1;
        let value = read(self);
        self.depth -= 1;
        value
    }

    /// After `{`: pairs up to `}`, a trailing comma allowed.
    fn object(&mut self) -> Option<Value> {
        let mut map = Map::new();
        loop {
            if self.eat('}') {
                return Some(Value::Object(map));
            }
            self.space();
            let key = match self.peek()? {
                '\'' | '"' => self.string()?,
                c if c.is_ascii_digit() || c == '-' => self.whole_number_key()?,
                _ => self.word()?,
            };
            if !self.eat(':') {
                return None;
            }
            map.insert(key, self.value()?);
            if self.eat('}') {
                return Some(Value::Object(map));
            }
            if !self.eat(',') {
                return None;
            }
        }
    }

    /// After `[` or `(`: values up to `close`, a trailing comma allowed.
    fn list(&mut self, close: char) -> Option<Value> {
        let mut items = Vec::new();
        loop {
            if self.eat(close) {
                return Some(Value::Array(items));
            }
            items.push(self.value()?);
            if self.eat(close) {
                return Some(Value::Array(items));
            }
            if !self.eat(',') {
                return None;
            }
        }
    }

    /// A bare word: `[A-Za-z_$][A-Za-z0-9_$]*`.
    fn word(&mut self) -> Option<String> {
        let start = self.at;
        while self
            .peek()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
        {
            self.at += 1;
        }
        let word: String = self.chars.get(start..self.at)?.iter().collect();
        word.chars()
            .next()
            .filter(|c| !c.is_ascii_digit())
            .map(|_| word)
    }

    /// The characters a number may hold, as they come.
    fn number_text(&mut self) -> Option<String> {
        let start = self.at;
        while self
            .peek()
            .is_some_and(|c| c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E'))
        {
            self.at += 1;
        }
        Some(self.chars.get(start..self.at)?.iter().collect())
    }

    /// A number: `[+-]?(1|1.|1.5|.5)`, then `e[+-]?7` at will; a finite one.
    fn number(&mut self) -> Option<Value> {
        let text = self.number_text()?;
        if !is_loose_number(&text) {
            return None;
        }
        let text = text.strip_prefix('+').unwrap_or(&text);
        if let Ok(value @ Value::Number(_)) = serde_json::from_str::<Value>(text) {
            return Some(value);
        }
        let float: f64 = text.parse().ok()?;
        Number::from_f64(float).map(Value::Number)
    }

    /// An object key that is a whole number (`{1: 'a'}`), kept as written; `{1.0: 'a'}` is not one.
    fn whole_number_key(&mut self) -> Option<String> {
        let text = self.number_text()?;
        let digits = text.strip_prefix('-').unwrap_or(&text);
        (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then_some(text)
    }

    /// `digits` hexadecimal digits, no sign.
    fn hex(&mut self, digits: usize) -> Option<u32> {
        let text: String = (0..digits).map(|_| self.bump()).collect::<Option<_>>()?;
        if !text.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        u32::from_str_radix(&text, 16).ok()
    }

    fn string(&mut self) -> Option<String> {
        let quote = self.bump()?;
        let mut out = String::new();
        loop {
            match self.bump()? {
                c if c == quote => return Some(out),
                '\\' => {
                    let escaped = self.bump()?;
                    match escaped {
                        'n' => out.push('\n'),
                        't' => out.push('\t'),
                        'r' => out.push('\r'),
                        'b' => out.push('\u{8}'),
                        'f' => out.push('\u{c}'),
                        '0' => out.push('\0'),
                        '\\' | '\'' | '"' | '/' => out.push(escaped),
                        'x' => out.push(char::from_u32(self.hex(2)?)?),
                        'U' => out.push(char::from_u32(self.hex(8)?)?),
                        'u' => {
                            let first = self.hex(4)?;
                            let code = if (0xD800..0xDC00).contains(&first) {
                                if self.bump()? != '\\' || self.bump()? != 'u' {
                                    return None;
                                }
                                let low = self.hex(4).filter(|l| (0xDC00..0xE000).contains(l))?;
                                0x10000 + ((first - 0xD800) << 10) + (low - 0xDC00)
                            } else {
                                first
                            };
                            out.push(char::from_u32(code)?);
                        }
                        other => {
                            out.push('\\');
                            out.push(other);
                        }
                    }
                }
                c => out.push(c),
            }
        }
    }
}

/// `[+-]?(D+|D+.D*|D*.D+)([eE][+-]?D+)?`: a number as a loose value writes it.
fn is_loose_number(text: &str) -> bool {
    fn unsigned(part: &str) -> &str {
        part.strip_prefix(['+', '-']).unwrap_or(part)
    }
    fn digits(part: &str) -> bool {
        part.bytes().all(|b| b.is_ascii_digit())
    }
    let (mantissa, exponent) = match unsigned(text).split_once(['e', 'E']) {
        Some((m, e)) => (m, Some(unsigned(e))),
        None => (unsigned(text), None),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    digits(whole)
        && digits(fraction)
        && (!whole.is_empty() || !fraction.is_empty())
        && exponent.is_none_or(|e| !e.is_empty() && digits(e))
}

/// `raw` shaped for `expected_kind`, with its optional `brief`.
fn shape_code_output(raw: Value, expected_kind: OutputKind) -> Result<ParsedCodeOutput, String> {
    match expected_kind {
        OutputKind::Data => parse_data_output(raw),
        OutputKind::Verdict => parse_verdict_output(raw),
        OutputKind::Text => parse_text_output(raw),
        OutputKind::Cards => parse_cards_output(raw),
        OutputKind::Code => parse_code_kind_output(raw),
        OutputKind::Asset => parse_asset_output(raw),
        OutputKind::Any => {
            let brief = match &raw {
                Value::Object(map) => extract_brief(map)?,
                Value::Null
                | Value::Bool(_)
                | Value::Number(_)
                | Value::String(_)
                | Value::Array(_) => None,
            };
            Ok(ParsedCodeOutput {
                value: FlowValue::Json(raw.clone()),
                json: raw,
                brief,
            })
        }
    }
}

fn extract_brief(map: &Map<String, Value>) -> Result<Option<String>, String> {
    match map.get("brief") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            Ok((!trimmed.is_empty()).then(|| trimmed.to_owned()))
        }
        Some(Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_)) => {
            Err("Field 'brief' must be a string or null.".to_owned())
        }
    }
}

fn parse_data_output(raw: Value) -> Result<ParsedCodeOutput, String> {
    match raw {
        Value::Object(map) => {
            let brief = extract_brief(&map)?;
            let obj = Value::Object(map);
            Ok(ParsedCodeOutput {
                value: FlowValue::Json(obj.clone()),
                json: obj,
                brief,
            })
        }
        other @ (Value::Null
        | Value::Bool(_)
        | Value::Number(_)
        | Value::String(_)
        | Value::Array(_)) => {
            let wrapped = json!({ "value": other });
            Ok(ParsedCodeOutput {
                value: FlowValue::Json(wrapped.clone()),
                json: wrapped,
                brief: None,
            })
        }
    }
}

fn parse_verdict_output(raw: Value) -> Result<ParsedCodeOutput, String> {
    let Value::Object(mut map) = raw else {
        return Err("Verdict output must be a JSON object.".to_owned());
    };
    let brief = extract_brief(&map)?;
    match map.get("verdict") {
        Some(Value::String(s)) if !s.trim().is_empty() => {}
        Some(Value::Bool(_)) => {}
        _ => {
            return Err(
                "Verdict output must contain a non-empty string or boolean 'verdict' field."
                    .to_owned(),
            );
        }
    }

    if let Some(raw_findings) = map.get("findings").filter(|v| !v.is_null()) {
        let Value::Array(items) = raw_findings else {
            return Err("Verdict 'findings' field must be an array.".to_owned());
        };
        let mut normalized = Vec::with_capacity(items.len());
        for (idx, item) in items.iter().enumerate() {
            normalized.push(normalize_finding(item, idx)?);
        }
        map.insert("findings".to_owned(), Value::Array(normalized));
    }

    let obj = Value::Object(map);
    Ok(ParsedCodeOutput {
        value: FlowValue::Json(obj.clone()),
        json: obj,
        brief,
    })
}

fn normalize_finding(item: &Value, idx: usize) -> Result<Value, String> {
    match item {
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return Err(format!("findings[{idx}] string must not be empty."));
            }
            Ok(json!({
                "severity": "error",
                "message": trimmed,
            }))
        }
        Value::Object(obj) => {
            let Some(msg) = obj
                .get("message")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return Err(format!(
                    "findings[{idx}].message must be a non-empty string."
                ));
            };
            let severity = match obj.get("severity") {
                None | Some(Value::Null) => "error",
                Some(Value::String(sev)) if sev == "error" || sev == "warning" => sev.as_str(),
                Some(_) => {
                    return Err(format!(
                        "findings[{idx}].severity must be 'error' or 'warning'."
                    ));
                }
            };
            let path = match obj.get("path") {
                None | Some(Value::Null) => None,
                Some(Value::String(p)) => Some(p.as_str()),
                Some(_) => {
                    return Err(format!("findings[{idx}].path must be a string or null."));
                }
            };
            let mut out = obj.clone();
            out.insert("severity".to_owned(), json!(severity));
            out.insert("message".to_owned(), json!(msg));
            if let Some(p) = path {
                out.insert("path".to_owned(), json!(p));
            }
            Ok(Value::Object(out))
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => Err(format!(
            "findings[{idx}] must be a string or finding object."
        )),
    }
}

fn parse_text_output(raw: Value) -> Result<ParsedCodeOutput, String> {
    match raw {
        Value::String(s) => {
            if s.trim().is_empty() {
                return Err("Text output must not be empty.".to_owned());
            }
            Ok(ParsedCodeOutput {
                value: FlowValue::Text(s.clone()),
                json: Value::String(s),
                brief: None,
            })
        }
        Value::Object(map) => {
            let brief = extract_brief(&map)?;
            let text = map
                .get("text")
                .or_else(|| map.get("content"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| {
                    "Text output object must contain a non-empty string 'text' field.".to_owned()
                })?
                .to_owned();
            Ok(ParsedCodeOutput {
                value: FlowValue::Text(text),
                json: Value::Object(map),
                brief,
            })
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => {
            Err("Text output must be a non-empty JSON string or object with 'text'.".to_owned())
        }
    }
}

fn parse_cards_output(raw: Value) -> Result<ParsedCodeOutput, String> {
    let (brief, items) = match &raw {
        Value::Array(arr) => (None, arr.as_slice()),
        Value::Object(map) => {
            let brief = extract_brief(map)?;
            let arr = map
                .get("cards")
                .and_then(Value::as_array)
                .ok_or_else(|| "Cards output object must contain a 'cards' array.".to_owned())?;
            (brief, arr.as_slice())
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {
            return Err(
                "Cards output must be a JSON array or an object with a 'cards' array.".to_owned(),
            );
        }
    };

    if items.is_empty() {
        return Err("Cards output must include at least one card.".to_owned());
    }
    for (idx, item) in items.iter().enumerate() {
        let Some(card) = item.as_object() else {
            return Err(format!("cards[{idx}] must be an object."));
        };
        if card
            .get("title")
            .and_then(Value::as_str)
            .is_none_or(|s| s.trim().is_empty())
        {
            return Err(format!("cards[{idx}].title must be a non-empty string."));
        }
        if card
            .get("brief")
            .and_then(Value::as_str)
            .is_none_or(|s| s.trim().is_empty())
        {
            return Err(format!("cards[{idx}].brief must be a non-empty string."));
        }
    }

    Ok(ParsedCodeOutput {
        value: FlowValue::Json(raw.clone()),
        json: raw,
        brief,
    })
}

fn parse_code_kind_output(raw: Value) -> Result<ParsedCodeOutput, String> {
    match raw {
        Value::Object(map) => {
            let brief = extract_brief(&map)?;
            let obj = Value::Object(map);
            Ok(ParsedCodeOutput {
                value: FlowValue::Json(obj.clone()),
                json: obj,
                brief,
            })
        }
        Value::String(s) => {
            if s.trim().is_empty() {
                return Err("Code output string must not be empty.".to_owned());
            }
            Ok(ParsedCodeOutput {
                value: FlowValue::Text(s.clone()),
                json: Value::String(s),
                brief: None,
            })
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => {
            Err("Code output must be a JSON object or non-empty string.".to_owned())
        }
    }
}

fn parse_asset_output(raw: Value) -> Result<ParsedCodeOutput, String> {
    match raw {
        Value::Object(map) => {
            let brief = extract_brief(&map)?;
            let has_path = map
                .get("path")
                .or_else(|| map.get("filename"))
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty());
            let has_assets = map
                .get("assets")
                .and_then(Value::as_array)
                .is_some_and(|a| !a.is_empty());
            if !has_path && !has_assets {
                return Err(
                    "Asset output object must contain a non-empty 'path'/'filename' or 'assets' array."
                        .to_owned(),
                );
            }
            let obj = Value::Object(map);
            Ok(ParsedCodeOutput {
                value: FlowValue::Json(obj.clone()),
                json: obj,
                brief,
            })
        }
        Value::String(s) if !s.trim().is_empty() => Ok(ParsedCodeOutput {
            value: FlowValue::Text(s.clone()),
            json: Value::String(s),
            brief: None,
        }),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => {
            Err("Asset output must be a JSON object or non-empty path string.".to_owned())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SECRET_REMOVED_MARK;

    const CASES: &str = include_str!("../../../tests/fixtures/code-output-cases.json");

    fn words(value: &Value) -> Vec<&str> {
        (value.as_array().into_iter().flatten())
            .filter_map(Value::as_str)
            .collect()
    }

    #[test]
    fn the_shared_cases_read_what_a_program_printed_as_the_editor_reads_it()
    -> Result<(), Box<dyn std::error::Error>> {
        let cases: Value = serde_json::from_str(CASES)?;
        for case in cases["stdout_cases"].as_array().into_iter().flatten() {
            let stdout = case["stdout"].as_str().unwrap_or_default();
            let read = read_code_stdout(stdout, &words(&case["declared"]));
            let expected = match case["error"].as_str() {
                Some(error) => Err(error.to_owned()),
                None => Ok(case["values"].clone()),
            };
            assert_eq!(read, expected, "{}", case["name"]);
        }
        for case in cases["contract_cases"].as_array().into_iter().flatten() {
            let kind: OutputKind = serde_json::from_value(case["kind"].clone())?;
            let fields: Vec<DataFieldDef> = serde_json::from_value(case["fields"].clone())?;
            let stdout = case["stdout"].as_str().unwrap_or_default();
            let read = parse_code_stdout(stdout, kind, Some(&fields)).map(|p| p.json);
            let expected = match case["error"].as_str() {
                Some(error) => Err(error.to_owned()),
                None => Ok(case["values"].clone()),
            };
            assert_eq!(read, expected, "{}", case["name"]);
        }
        Ok(())
    }

    #[test]
    fn only_a_declared_field_is_read_from_a_key_value_line_and_other_kinds_read_json_lines()
    -> Result<(), String> {
        assert_eq!(read_code_line("step: 5", &[]), None);
        assert_eq!(
            read_code_line("  step:5  ", &["step"]),
            Some(Map::from_iter([("step".to_owned(), json!(5))]))
        );
        let verdict = parse_code_stdout(
            "checking\n{\"verdict\": \"approved\"}\n",
            OutputKind::Verdict,
            None,
        )?;
        assert_eq!(verdict.json, json!({"verdict": "approved"}));
        let nested = format!("{}1{}", "[".repeat(80), "]".repeat(80));
        assert_eq!(read_code_line(&format!("{{'deep': {nested}}}"), &[]), None);
        Ok(())
    }

    #[test]
    fn a_key_printed_by_the_program_is_masked_and_each_line_still_reads() {
        let key = format!("sk-{}", "a1".repeat(12));
        let raw = format!(
            "using {key}\n{{'token': '{key}', 'step': 2}}\n{{\"token\": \"{key}\", \"n\": 1}}\nstep: 3\n"
        );
        let masked = mask_code_stdout(&raw);
        assert!(!masked.contains(&key), "{masked}");
        assert_eq!(masked.lines().count(), 4);
        assert_eq!(
            read_code_stdout(&masked, &["step"]),
            Ok(json!({"token": SECRET_REMOVED_MARK, "step": 3, "n": 1}))
        );
        assert!(matches!(mask_code_stdout("step: 3\n"), Cow::Borrowed(_)));
    }

    #[test]
    fn a_private_key_printed_over_several_lines_is_masked_whole() {
        // Built here, so no key block sits in the source.
        let body = format!("MIIEvQIBADANBgkqhkiG9w0BAQEFAASC{}", "Ab12".repeat(8));
        let tail = format!("{}/+Qz9", "xY7w".repeat(10));
        let block = format!(
            "-----BEGIN RSA {k}\n{body}\n{tail}\n-----END RSA {k}",
            k = "PRIVATE KEY-----"
        );
        let raw = format!("key read\n{block}\nstep: 4\n{{\"done\": true}}\n");
        let masked = mask_code_stdout(&raw);
        assert!(
            !masked.contains(&body) && !masked.contains(&tail),
            "{masked}"
        );
        assert_eq!(
            read_code_stdout(&masked, &["step"]),
            Ok(json!({"step": 4, "done": true}))
        );
    }

    #[test]
    fn rejects_empty_non_json_and_trailing_json_documents() {
        for bad in [
            "",
            "   \n\t ",
            "not json",
            r#"{"a":1} {"b":2}"#,
            "{\"a\":1}\ntrailing",
        ] {
            assert!(
                parse_code_output(bad, OutputKind::Data).is_err(),
                "expected error for stdout: {bad:?}"
            );
        }
    }

    #[test]
    fn wraps_non_object_json_values_for_data_kind() -> Result<(), String> {
        for (raw, expected) in [
            ("[1, 2, 3]", json!({"value": [1, 2, 3]})),
            ("42", json!({"value": 42})),
            ("true", json!({"value": true})),
            ("\"hello\"", json!({"value": "hello"})),
            ("null", json!({"value": null})),
        ] {
            let parsed = parse_code_output(raw, OutputKind::Data)?;
            assert_eq!(parsed.json, expected);
            assert_eq!(parsed.value, FlowValue::Json(expected));
            assert_eq!(parsed.brief, None);
        }

        let obj_out = parse_code_output(
            r#"{"count": 3, "brief": "Processed 3 items"}"#,
            OutputKind::Data,
        )?;
        assert_eq!(obj_out.brief.as_deref(), Some("Processed 3 items"));
        assert_eq!(
            obj_out.json,
            json!({"count": 3, "brief": "Processed 3 items"})
        );
        Ok(())
    }

    #[test]
    fn normalizes_shorthand_findings_in_verdict_and_validates_shape() -> Result<(), String> {
        let parsed = parse_code_output(
            r#"{
                "verdict": "rejected",
                "brief": "2 checks failed",
                "findings": [
                    "Missing integration test",
                    {"severity": "warning", "message": "Slow step", "path": "src/main.rs"}
                ]
            }"#,
            OutputKind::Verdict,
        )?;
        assert_eq!(parsed.brief.as_deref(), Some("2 checks failed"));
        assert_eq!(
            parsed.json["findings"],
            json!([
                {"severity": "error", "message": "Missing integration test"},
                {"severity": "warning", "message": "Slow step", "path": "src/main.rs"}
            ])
        );

        assert!(parse_code_output(r#"{"findings": ["oops"]}"#, OutputKind::Verdict).is_err());
        assert!(parse_code_output(r#"{"verdict": ""}"#, OutputKind::Verdict).is_err());
        assert!(
            parse_code_output(
                r#"{"verdict": "approved", "findings": [""]}"#,
                OutputKind::Verdict
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn validates_text_cards_and_code_shapes() -> Result<(), String> {
        let t1 = parse_code_output(r#""plain text""#, OutputKind::Text)?;
        assert_eq!(t1.value, FlowValue::Text("plain text".to_owned()));
        assert_eq!(t1.brief, None);

        let t2 = parse_code_output(
            r#"{"text": "report body", "brief": "Short summary"}"#,
            OutputKind::Text,
        )?;
        assert_eq!(t2.value, FlowValue::Text("report body".to_owned()));
        assert_eq!(t2.brief.as_deref(), Some("Short summary"));
        assert!(parse_code_output(r#"{"wrong": 1}"#, OutputKind::Text).is_err());

        let c1 = parse_code_output(
            r#"{"cards": [{"title": "T1", "brief": "B1"}], "brief": "1 card"}"#,
            OutputKind::Cards,
        )?;
        assert_eq!(c1.brief.as_deref(), Some("1 card"));
        assert!(parse_code_output(r#"{"cards": []}"#, OutputKind::Cards).is_err());
        assert!(parse_code_output(r#"[{"title": "", "brief": "B1"}]"#, OutputKind::Cards).is_err());

        let code1 = parse_code_output(
            r#"{"files_changed": ["a.rs"], "brief": "Updated a.rs"}"#,
            OutputKind::Code,
        )?;
        assert_eq!(code1.brief.as_deref(), Some("Updated a.rs"));
        assert!(parse_code_output("123", OutputKind::Code).is_err());
        Ok(())
    }
}
