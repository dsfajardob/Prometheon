//! Pure stdout reader, JSON parser & shape validator for `NodeKind::Code` outputs.
//!
//! [`parse_code_output`] reads a stdout that is exactly one JSON document. [`parse_code_stdout`]
//! reads that too, and otherwise the program's lines ([`read_code_stdout`]): a JSON object, a
//! loose object as Python or JavaScript print it, or `key: value` for a field the node declares;
//! any other line is a log line, never an error.

use std::borrow::Cow;

use flow_contracts::{FlowValue, OutputKind, projects_agents::DataFieldDef};
use serde::Deserialize;
use serde_json::{Map, Number, Value, json};

use crate::{mask_json_text, output_checks::data_field_findings};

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
/// (`Required field 'step' is missing.`). Fields beyond the list are kept. `stdout` is read as it
/// is given: mask it first ([`mask_code_stdout`]).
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
    let raw = read_code_stdout(stdout, &declared)?;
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
/// document, as before. Otherwise each line that gives values ([`read_code_line`]) is merged
/// into one object: a key printed again replaces the earlier value (shallow, lists do not pile
/// up). `declared` are the field names the node declares.
///
/// # Errors
/// [`NO_VALUES_PRINTED`] when no line gave a key.
pub fn read_code_stdout(stdout: &str, declared: &[&str]) -> Result<Value, String> {
    let trimmed = stdout.trim();
    let mut de = serde_json::Deserializer::from_str(trimmed);
    if let Ok(whole) = Value::deserialize(&mut de)
        && de.end().is_ok()
    {
        return Ok(whole);
    }
    let mut merged = Map::new();
    for line in stdout.lines() {
        merged.extend(read_code_line(line, declared).into_iter().flatten());
    }
    if merged.is_empty() {
        return Err(NO_VALUES_PRINTED.to_owned());
    }
    Ok(Value::Object(merged))
}

/// The values of one printed line, the first that reads: a JSON object; a loose object (single
/// quotes, `True` / `False` / `None`, bare word keys, a trailing comma, nested the same way);
/// `key: value` or `key = value` when `key` is in `declared`, the value read as JSON when it is
/// JSON, else as text. `None` is a log line.
#[must_use]
pub fn read_code_line(line: &str, declared: &[&str]) -> Option<Map<String, Value>> {
    let line = line.trim();
    if line.starts_with('{') {
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(line) {
            return Some(map);
        }
        return match Loose::read(line) {
            Some(Value::Object(map)) => Some(map),
            Some(_) | None => None,
        };
    }
    let sep = line.find([':', '='])?;
    let key = unquoted(line.get(..sep)?.trim());
    if !declared.contains(&key) {
        return None;
    }
    let text = line.get(sep + 1..)?.trim();
    let value =
        serde_json::from_str::<Value>(text).unwrap_or_else(|_| Value::String(text.to_owned()));
    Some(Map::from_iter([(key.to_owned(), value)]))
}

/// `text` without one pair of matching quotes around it.
fn unquoted(text: &str) -> &str {
    ['"', '\'']
        .iter()
        .find_map(|q| text.strip_prefix(*q)?.strip_suffix(*q))
        .unwrap_or(text)
}

/// A program's stdout with each key-shaped value replaced by the mark, as a JSON answer is
/// masked ([`mask_json_text`]): the whole of it when it is one JSON document, else line by line,
/// so each line still reads as it did.
#[must_use]
pub fn mask_code_stdout(raw: &str) -> Cow<'_, str> {
    if serde_json::from_str::<Value>(raw.trim()).is_ok() {
        return mask_json_text(raw);
    }
    let mut out = String::with_capacity(raw.len());
    let mut changed = false;
    for piece in raw.split_inclusive('\n') {
        let line = piece.trim_end_matches(['\n', '\r']);
        let masked = mask_json_text(line);
        changed |= matches!(masked, Cow::Owned(_));
        out.push_str(&masked);
        out.push_str(&piece[line.len()..]);
    }
    if changed {
        Cow::Owned(out)
    } else {
        Cow::Borrowed(raw)
    }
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
                c if c.is_ascii_digit() || c == '-' => self.number()?.to_string(),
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

    fn number(&mut self) -> Option<Value> {
        let start = self.at;
        while self
            .peek()
            .is_some_and(|c| c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E'))
        {
            self.at += 1;
        }
        let text: String = self.chars.get(start..self.at)?.iter().collect();
        let text = text.strip_prefix('+').unwrap_or(&text);
        if let Ok(value @ Value::Number(_)) = serde_json::from_str::<Value>(text) {
            return Some(value);
        }
        let float: f64 = text.parse().ok()?;
        Number::from_f64(float).map(Value::Number)
    }

    fn hex(&mut self, digits: usize) -> Option<u32> {
        let text: String = (0..digits).map(|_| self.bump()).collect::<Option<_>>()?;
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
    fn a_key_printed_by_the_program_is_masked_line_by_line_and_each_line_still_reads() {
        let key = format!("sk-{}", "a1".repeat(12));
        let raw = format!("using {key}\n{{'token': '{key}', 'step': 2}}\nstep: 3\n");
        let masked = mask_code_stdout(&raw);
        assert!(!masked.contains(&key), "{masked}");
        assert_eq!(masked.lines().count(), 3);
        assert_eq!(
            read_code_stdout(&masked, &["step"]).map(|v| v["step"].clone()),
            Ok(json!(3))
        );
        assert!(matches!(mask_code_stdout("step: 3\n"), Cow::Borrowed(_)));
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
