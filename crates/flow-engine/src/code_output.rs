//! Pure stdout JSON parser & shape validator for `NodeKind::Code` outputs.

use flow_contracts::{FlowValue, OutputKind};
use serde::Deserialize;
use serde_json::{Map, Value, json};

/// Normalized output parsed from a `NodeKind::Code` stdout JSON document.
#[derive(Clone, Debug, PartialEq)]
pub struct ParsedCodeOutput {
    pub value: FlowValue,
    pub json: Value,
    pub brief: Option<String>,
}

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
