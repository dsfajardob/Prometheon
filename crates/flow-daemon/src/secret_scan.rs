#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{collections::HashSet, sync::OnceLock};

use flow_contracts::FieldValidationError;
use serde::Deserialize;

const EMBEDDED_SECRET_PATTERNS_JSON: &str =
    include_str!("../../../definitions/secret-patterns.json");
const MIN_VARIABLE_VALUE_LEN: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretCharset {
    Key,
    UpperAlnum,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct KeyShape {
    pub id: String,
    pub description: String,
    pub prefix: String,
    pub charset: SecretCharset,
    pub min_length: usize,
    #[serde(default)]
    pub requires_digit: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct LineMarker {
    pub id: String,
    pub description: String,
    pub starts: String,
    pub ends: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct SecretPatterns {
    pub schema_version: u32,
    pub key_shapes: Vec<KeyShape>,
    pub line_markers: Vec<LineMarker>,
    pub key_variables: Vec<String>,
}

static SECRET_PATTERNS: OnceLock<SecretPatterns> = OnceLock::new();

/// Parses and validates a `definitions/secret-patterns.json` payload.
pub fn parse_secret_patterns(raw_json: &str) -> Result<SecretPatterns, String> {
    let parsed: SecretPatterns =
        serde_json::from_str(raw_json).map_err(|err| format!("invalid secret-patterns.json: {err}"))?;
    if parsed.schema_version != 1 {
        return Err(format!("unsupported secret-patterns schema_version {}", parsed.schema_version));
    }
    let mut seen_ids = HashSet::new();
    let mut claim_id = |id: &str, label: &str| -> Result<(), String> {
        if id.trim().is_empty() { return Err(format!("{label} must be non-empty")); }
        if !seen_ids.insert(id.to_owned()) { return Err(format!("duplicate secret pattern id '{id}'")); }
        Ok(())
    };
    for (idx, s) in parsed.key_shapes.iter().enumerate() {
        claim_id(&s.id, &format!("key_shapes[{idx}].id"))?;
        if s.description.trim().is_empty() || s.prefix.trim().is_empty() || s.min_length == 0 {
            return Err(format!("key_shapes[{idx}] requires non-empty description/prefix and min_length >= 1"));
        }
    }
    for (idx, m) in parsed.line_markers.iter().enumerate() {
        claim_id(&m.id, &format!("line_markers[{idx}].id"))?;
        if m.description.trim().is_empty() || m.starts.trim().is_empty() || m.ends.trim().is_empty() {
            return Err(format!("line_markers[{idx}] requires non-empty description, starts, and ends"));
        }
    }
    for (idx, name) in parsed.key_variables.iter().enumerate() {
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return Err(format!("key_variables[{idx}] '{name}' is invalid"));
        }
        claim_id(name, &format!("key_variables[{idx}]"))?;
    }
    Ok(parsed)
}

fn patterns() -> &'static SecretPatterns {
    SECRET_PATTERNS.get_or_init(|| match parse_secret_patterns(EMBEDDED_SECRET_PATTERNS_JSON) {
        Ok(parsed) => parsed,
        Err(err) => panic!("invalid embedded definitions/secret-patterns.json: {err}"),
    })
}

const fn is_key_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
}

const fn matches_charset(byte: u8, charset: SecretCharset) -> bool {
    match charset {
        SecretCharset::Key => is_key_byte(byte),
        SecretCharset::UpperAlnum => byte.is_ascii_uppercase() || byte.is_ascii_digit(),
    }
}

fn has_odd_backslashes_before(bytes: &[u8], idx: usize) -> bool {
    let mut cursor = idx;
    while cursor > 0 && bytes[cursor - 1] == b'\\' { cursor -= 1; }
    (idx - cursor) % 2 == 1
}

fn is_word_start(bytes: &[u8], idx: usize) -> bool {
    idx == 0
        || !is_key_byte(bytes[idx - 1])
        || (matches!(bytes[idx - 1], b'n' | b'r' | b't') && has_odd_backslashes_before(bytes, idx - 1))
}

fn skip_hspace(bytes: &[u8], mut pos: usize) -> usize {
    while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') { pos += 1; }
    pos
}

fn consume_optional_quote(bytes: &[u8], pos: usize) -> usize {
    if bytes.get(pos..pos + 2) == Some(b"\\\"") { pos + 2 }
    else if bytes.get(pos).is_some_and(|b| matches!(b, b'"' | b'\'')) { pos + 1 }
    else { pos }
}

fn consume_line_break(bytes: &[u8], pos: usize) -> Option<usize> {
    if bytes.get(pos..pos + 2) == Some(b"\r\n") { Some(pos + 2) }
    else if bytes.get(pos).is_some_and(|b| matches!(b, b'\n' | b'\r')) { Some(pos + 1) }
    else if bytes.get(pos..pos + 4) == Some(b"\\r\\n") { Some(pos + 4) }
    else if matches!(bytes.get(pos..pos + 2), Some(b"\\n" | b"\\r")) { Some(pos + 2) }
    else { None }
}

fn count_key_run(bytes: &[u8], start: usize) -> usize {
    bytes[start..].iter().take_while(|&&b| is_key_byte(b)).count()
}

fn has_secret_value_at(bytes: &[u8], start: usize) -> bool {
    let pos = skip_hspace(bytes, consume_optional_quote(bytes, skip_hspace(bytes, start)));
    if count_key_run(bytes, pos) >= MIN_VARIABLE_VALUE_LEN { return true; }
    let Some(next_line) = consume_line_break(bytes, pos) else { return false; };
    let next = skip_hspace(bytes, consume_optional_quote(bytes, skip_hspace(bytes, next_line)));
    count_key_run(bytes, next) >= MIN_VARIABLE_VALUE_LEN
}

fn consume_matching_key_close_quote(bytes: &[u8], start: usize, end: usize) -> usize {
    if start >= 2 && bytes[start - 1] == b'"' && has_odd_backslashes_before(bytes, start - 1)
        && bytes.get(end..end + 2) == Some(b"\\\"")
    {
        return end + 2;
    }
    if start >= 1 && bytes.get(end) == Some(&bytes[start - 1]) && matches!(bytes[start - 1], b'"' | b'\'') {
        return end + 1;
    }
    end
}

fn matches_key_shape(text: &str, shape: &KeyShape) -> bool {
    let bytes = text.as_bytes();
    let step = shape.prefix.chars().next().map_or(1, char::len_utf8);
    let mut offset = 0usize;
    while let Some(rel) = text[offset..].find(&shape.prefix) {
        let start = offset + rel;
        offset = start + step;
        if !is_word_start(bytes, start) { continue; }
        let (mut len, mut has_digit) = (0usize, false);
        for &b in &bytes[start + shape.prefix.len()..] {
            if !matches_charset(b, shape.charset) { break; }
            len += 1;
            has_digit |= b.is_ascii_digit();
        }
        if len >= shape.min_length && (!shape.requires_digit || has_digit) { return true; }
    }
    false
}

fn matches_line_marker(text: &str, marker: &LineMarker) -> bool {
    text.split(['\n', '\r'])
        .flat_map(|line| line.split("\\n"))
        .flat_map(|line| line.split("\\r"))
        .any(|line| {
            line.find(&marker.starts)
                .is_some_and(|i| line[i + marker.starts.len()..].contains(&marker.ends))
        })
}

fn has_assigned_variable(text: &str, name: &str) -> bool {
    let bytes = text.as_bytes();
    let mut offset = 0usize;
    while let Some(rel) = text[offset..].find(name) {
        let (start, end) = (offset + rel, offset + rel + name.len());
        offset = end;
        if !is_word_start(bytes, start) { continue; }
        let sep_pos = skip_hspace(bytes, consume_matching_key_close_quote(bytes, start, end));
        if bytes.get(sep_pos).is_some_and(|b| matches!(b, b'=' | b':'))
            && has_secret_value_at(bytes, sep_pos + 1)
        {
            return true;
        }
    }
    false
}

fn detect_secret_pattern_with<'a>(text: &str, defs: &'a SecretPatterns) -> Option<&'a str> {
    defs.key_shapes.iter().find(|s| matches_key_shape(text, s)).map(|s| s.id.as_str())
        .or_else(|| defs.line_markers.iter().find(|m| matches_line_marker(text, m)).map(|m| m.id.as_str()))
        .or_else(|| defs.key_variables.iter().find(|v| has_assigned_variable(text, v)).map(String::as_str))
}

/// Detects embedded API keys and secret assignments disallowed by the zero-credential policy,
/// returning the matched shape id, line marker id, or variable name from
/// `definitions/secret-patterns.json`.
#[must_use]
pub fn detect_secret_pattern(text: &str) -> Option<&'static str> {
    detect_secret_pattern_with(text, patterns())
}

fn find_secret_in_json<'a>(value: &serde_json::Value, defs: &'a SecretPatterns) -> Option<(String, &'a str)> {
    fn visit<'a>(value: &serde_json::Value, path: &str, defs: &'a SecretPatterns) -> Option<(String, &'a str)> {
        match value {
            serde_json::Value::String(text) => detect_secret_pattern_with(text, defs).map(|p| (path.to_owned(), p)),
            serde_json::Value::Array(items) => items.iter().enumerate().find_map(|(idx, item)| {
                let child = if path.is_empty() { format!("[{idx}]") } else { format!("{path}[{idx}]") };
                visit(item, &child, defs)
            }),
            serde_json::Value::Object(map) => map.iter().find_map(|(key, val)| {
                let child = if path.is_empty() { key.clone() } else { format!("{path}.{key}") };
                if let Some(var_name) = defs.key_variables.iter().find(|n| n.as_str() == key)
                    && val.as_str().is_some_and(|s| has_secret_value_at(s.as_bytes(), 0))
                {
                    return Some((child, var_name.as_str()));
                }
                detect_secret_pattern_with(key, defs).map(|p| (child.clone(), p)).or_else(|| visit(val, &child, defs))
            }),
            serde_json::Value::Null | serde_json::Value::Bool(_) | serde_json::Value::Number(_) => None,
        }
    }
    visit(value, "", defs)
}

/// Checks every serialized text field and secret-named JSON key of `value`, returning a
/// structured [`FieldValidationError`] (`forbidden_secret`) naming the offending field.
pub fn ensure_no_secret<T: serde::Serialize>(value: &T) -> Result<(), FieldValidationError> {
    let Some((field, pattern)) = serde_json::to_value(value).ok().and_then(|v| find_secret_in_json(&v, patterns())) else {
        return Ok(());
    };
    let field = if field.is_empty() { "payload".to_owned() } else { field };
    let message = format!(
        "Field '{field}' contains forbidden secret/API-key pattern ({pattern}); Prometheon enforces a zero-credential policy"
    );
    Err(FieldValidationError { field, code: "forbidden_secret".to_owned(), message })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHARED_CASES_JSON: &str = include_str!("../../../tests/fixtures/secret-scan-cases.json");

    #[derive(Deserialize)]
    struct SecretScanCase {
        text: String,
        expected: Option<String>,
    }

    #[test]
    fn shared_secret_scan_cases_match_embedded_definition() -> Result<(), Box<dyn std::error::Error>> {
        let cases: Vec<SecretScanCase> = serde_json::from_str(SHARED_CASES_JSON)?;
        assert!(!cases.is_empty());
        for case in &cases {
            assert_eq!(detect_secret_pattern(&case.text), case.expected.as_deref(), "case text={:?}", case.text);
        }
        Ok(())
    }

    #[test]
    fn ensure_no_secret_allows_safe_fields_and_names_offending_field() {
        assert!(ensure_no_secret(&serde_json::json!({
            "env_names": ["OPENAI_API_KEY", "GITHUB_TOKEN"],
            "OPENAI_API_KEY": "",
            "ANTHROPIC_API_KEY": "required",
            "GEMINI_API_KEY": "<your key>",
        })).is_ok());
        let err = ensure_no_secret(&serde_json::json!({ "OPENAI_API_KEY": "a1a1a1a1a1a1a1a1" }));
        assert!(matches!(err, Err(e) if e.field == "OPENAI_API_KEY" && e.code == "forbidden_secret"));
    }

    #[test]
    fn parse_secret_patterns_rejects_bad_charset_empty_prefix_and_duplicate_id() {
        assert!(parse_secret_patterns(EMBEDDED_SECRET_PATTERNS_JSON).is_ok());
        assert!(parse_secret_patterns(r#"{"schema_version":1,"key_shapes":[{"id":"x","description":"d","prefix":"p","charset":"bogus","min_length":10}],"line_markers":[],"key_variables":[]}"#).is_err());
        assert!(parse_secret_patterns(r#"{"schema_version":1,"key_shapes":[{"id":"x","description":"d","prefix":"","charset":"key","min_length":10}],"line_markers":[],"key_variables":[]}"#).is_err());
        assert!(parse_secret_patterns(r#"{"schema_version":1,"key_shapes":[{"id":"dup","description":"d","prefix":"a","charset":"key","min_length":10},{"id":"dup","description":"d","prefix":"b","charset":"key","min_length":10}],"line_markers":[],"key_variables":[]}"#).is_err());
    }
}
