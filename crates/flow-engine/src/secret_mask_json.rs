//! Masks a JSON text so that it still parses. [`crate::mask_secrets`] over the text keeps JSON
//! valid but for one case: a number after an upper-case key name (`"NEXT_PAGE_TOKEN":
//! 12345678901234567`) becomes a bare mark. Then the text is masked value by value instead: each
//! string (keys too), and a string or number that the mask removes only for the name before it
//! becomes the string [`SECRET_REMOVED_MARK`].

use std::borrow::Cow;

use serde_json::{Map, Value};

use crate::secret_mask::{SECRET_REMOVED_MARK, mask_secrets};

/// `raw` with each key-shaped value replaced by the mark; borrows when none. A JSON text comes
/// back as JSON; a text that is not JSON is masked as text.
#[must_use]
pub fn mask_json_text(raw: &str) -> Cow<'_, str> {
    let Cow::Owned(masked) = mask_secrets(raw) else {
        return Cow::Borrowed(raw);
    };
    if parses(&masked) {
        return Cow::Owned(masked);
    }
    let Ok(mut value) = serde_json::from_str::<Value>(raw) else {
        return Cow::Owned(masked);
    };
    mask_values(&mut value);
    let walked = value.to_string();
    match mask_secrets(&walked) {
        Cow::Owned(again) if parses(&again) => Cow::Owned(again),
        Cow::Owned(_) | Cow::Borrowed(_) => Cow::Owned(walked),
    }
}

/// `value` with each key-shaped value replaced by the mark, as [`mask_json_text`] masks its text.
#[must_use]
pub fn mask_json_value(value: Value) -> Value {
    let Ok(raw) = serde_json::to_string(&value) else {
        let mut value = value;
        mask_values(&mut value);
        return value;
    };
    match mask_json_text(&raw) {
        Cow::Borrowed(_) => value,
        Cow::Owned(masked) => serde_json::from_str(&masked).unwrap_or_else(|_| {
            let mut value = value;
            mask_values(&mut value);
            value
        }),
    }
}

/// A JSON text that was masked as plain text before it was read (a CLI's stream is masked as it
/// arrives, and its answer is JSON inside a JSON string) made JSON again: a bare mark where a
/// value stood after a key name (`"NAME": [secret removed]`, a number the mask removed for its
/// name) becomes the string mark, as [`mask_json_text`] gives it. Borrows when that is not the
/// case or the text then still is no JSON object or array.
#[must_use]
pub fn mend_masked_json(text: &str) -> Cow<'_, str> {
    let lead = text.trim_start().as_bytes().first();
    if !text.contains(SECRET_REMOVED_MARK) || !matches!(lead, Some(b'{' | b'[')) || parses(text) {
        return Cow::Borrowed(text);
    }
    let (bytes, mark) = (text.as_bytes(), SECRET_REMOVED_MARK.as_bytes());
    let (mut out, mut i, mut in_string, mut escaped) = (Vec::new(), 0, false, false);
    while i < bytes.len() {
        let byte = bytes[i];
        let after_name = || {
            let before = out.iter().rev().find(|b: &&u8| !b.is_ascii_whitespace());
            before == Some(&b':')
        };
        if !in_string && bytes[i..].starts_with(mark) && after_name() {
            out.push(b'"');
            out.extend_from_slice(mark);
            out.push(b'"');
            i += mark.len();
            continue;
        }
        (in_string, escaped) = match (in_string, escaped, byte) {
            (true, false, b'\\') => (true, true),
            (true, false, b'"') | (false, _, b'"') => (!in_string, false),
            (state, _, _) => (state, false),
        };
        out.push(byte);
        i += 1;
    }
    match String::from_utf8(out) {
        Ok(mended)
            if serde_json::from_str::<Value>(&mended)
                .is_ok_and(|value| value.is_object() || value.is_array()) =>
        {
            Cow::Owned(mended)
        }
        Ok(_) | Err(_) => Cow::Borrowed(text),
    }
}

fn parses(text: &str) -> bool {
    serde_json::from_str::<serde::de::IgnoredAny>(text).is_ok()
}

fn mask_values(value: &mut Value) {
    match value {
        Value::String(text) => {
            if let Cow::Owned(masked) = mask_secrets(text) {
                *text = masked;
            }
        }
        Value::Array(items) => items.iter_mut().for_each(mask_values),
        Value::Object(map) => {
            let entries: Vec<(String, Value)> = std::mem::take(map)
                .into_iter()
                .map(|(key, mut item)| {
                    mask_after_name(&key, &mut item);
                    mask_values(&mut item);
                    (mask_secrets(&key).into_owned(), item)
                })
                .collect();
            map.extend(entries);
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

/// A string or number that the mask removes for the name before it, as in `"NAME": value`.
fn mask_after_name(key: &str, item: &mut Value) {
    if !matches!(item, Value::String(_) | Value::Number(_)) {
        return;
    }
    let mut one = Map::new();
    one.insert(key.to_owned(), item.clone());
    let pair = Value::Object(one).to_string();
    let Cow::Owned(masked) = mask_secrets(&pair) else {
        return;
    };
    *item = match serde_json::from_str::<Map<String, Value>>(&masked) {
        Ok(back) => match back.into_iter().next() {
            Some((_, value)) => value,
            None => Value::String(SECRET_REMOVED_MARK.to_owned()),
        },
        Err(_) => Value::String(SECRET_REMOVED_MARK.to_owned()),
    };
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{collect_secret_pattern_hits, flow_portability::patterns};

    const MARK: &str = SECRET_REMOVED_MARK;

    /// A key of the first shape and the first key variable's name, built at run time.
    fn key_and_name() -> (String, String) {
        let Ok(pats) = patterns() else {
            panic!("the patterns load")
        };
        let (Some(shape), Some(name)) = (pats.key_shapes.first(), pats.key_variables.first())
        else {
            panic!("a shape and a variable")
        };
        let key = format!("{}7{}", shape.prefix, "q".repeat(shape.min_length + 4));
        (key, name.clone())
    }

    fn parsed(text: &str) -> Value {
        let hits = collect_secret_pattern_hits(text);
        assert!(hits.is_empty(), "{hits:?} in {text}");
        match serde_json::from_str(text) {
            Ok(value) => value,
            Err(err) => panic!("{err}: {text}"),
        }
    }

    #[test]
    fn a_number_after_a_key_name_becomes_the_mark_and_the_text_still_parses() {
        let (key, name) = key_and_name();
        let doc = json!({
            "NEXT_PAGE_TOKEN": 12_345_678_901_234_567_u64,
            "count": 12_345_678_901_234_567_u64,
            "note": format!("use {key} now"),
            "env": { name.as_str(): "abcdefghij1234567890" },
            "rows": [{ "SERVICE_TOKEN": 98_765_432_109_876_543_u64 }],
        });
        let raw = doc.to_string();
        assert!(!parses(&mask_secrets(&raw)), "the plain mask breaks it");
        let back = parsed(&mask_json_text(&raw));
        assert_eq!(back["NEXT_PAGE_TOKEN"], MARK);
        assert_eq!(back["count"], 12_345_678_901_234_567_u64);
        assert_eq!(back["note"], format!("use {MARK} now"));
        assert_eq!(back["env"][name.as_str()], MARK);
        assert_eq!(back["rows"][0]["SERVICE_TOKEN"], MARK);
        assert_eq!(mask_json_value(doc), back);
    }

    #[test]
    fn a_json_answer_masked_as_text_reads_as_json_again() {
        let (key, name) = key_and_name();
        let number = "1234567890".repeat(2);
        let answer =
            format!("{{\"{name}\": {number},\n \"note\": \"use {key} : x\", \"count\": 3}}");
        // The stream masks the CLI's line, the answer is a JSON string in it.
        let line = json!({ "result": answer }).to_string();
        let masked = mask_secrets(&line);
        let read = parsed(&masked)["result"].as_str().map(str::to_owned);
        let Some(read) = read else {
            panic!("the line still parses: {masked}")
        };
        assert!(!parses(&read), "the plain mask breaks the answer: {read}");
        let back = parsed(&mend_masked_json(&read));
        assert_eq!(
            back,
            json!({ name.as_str(): MARK, "note": format!("use {MARK} : x"), "count": 3 })
        );
        assert_eq!(back, parsed(&mask_json_text(&answer)));
        // Text that is JSON already, or that is no JSON object, comes back as it was.
        for kept in [
            "{\"a\": 1}",
            "[secret removed]",
            "note: [secret removed]",
            "{ A: [secret removed] }",
        ] {
            assert!(matches!(mend_masked_json(kept), Cow::Borrowed(_)), "{kept}");
        }
    }

    #[test]
    fn a_text_that_masks_cleanly_is_masked_as_text() {
        let (key, _) = key_and_name();
        let raw = json!({ "a": key, "b": 1 }).to_string();
        assert_eq!(mask_json_text(&raw), mask_secrets(&raw));
        assert!(matches!(mask_json_text("{\"b\":1}"), Cow::Borrowed(_)));
        assert_eq!(
            mask_json_text(&format!("not json {key}")),
            format!("not json {MARK}")
        );
    }
}
