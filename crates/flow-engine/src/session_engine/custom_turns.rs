//! What a step takes of the values in its reach (`FlowTurnDef::inputs`): an output an earlier
//! step hands on, or what the session was asked ([`FLOW_INPUT_SOURCE`]). Pure, over the
//! handoff values; a value an entry leaves out is copied nowhere. The step rules (name, id,
//! last nodes) are in [`crate::custom_turns`].

use std::borrow::Cow;

use flow_contracts::{FLOW_INPUT_SOURCE, FlowTurnDef, FlowValue, StepInputDef};
use serde_json::{Map, Value};

/// The entry of `step` that narrows `source`: of two, the stricter (an entry of a node that is
/// off goes to its stand-ins). An entry that names no value in the step's reach is never asked
/// for, so it changes nothing.
#[must_use]
pub fn step_input<'a>(step: &'a FlowTurnDef, source: &str) -> Option<&'a StepInputDef> {
    (step.inputs.iter().flatten())
        .filter(|i| i.source() == source)
        .min_by_key(|i| strictness(i))
}

/// How much an entry leaves out: `none` most, then `selected_fields`, then `whole`.
pub(super) fn strictness(entry: &StepInputDef) -> u8 {
    match entry {
        StepInputDef::None { .. } => 0,
        StepInputDef::SelectedFields { .. } => 1,
        StepInputDef::Whole { .. } => 2,
    }
}

/// What a step takes of `value` under `entry`: no entry or `whole`, the value; `none`, empty
/// text; `selected_fields`, only the named top-level fields of a JSON object (of text that
/// parses as one too, kept as text), a field it does not have left out, and empty text for a
/// value that is not structured (plain text, an array, an asset, a workspace). A skipped value
/// stays skipped. "Nothing" keeps the value off the step's port, so off its prompt; it does not
/// hide the earlier steps' code, the card's text or talk lines from its agents.
#[must_use]
pub fn take_input(entry: Option<&StepInputDef>, value: &FlowValue) -> FlowValue {
    if value.is_skip() {
        return FlowValue::Skip;
    }
    let fields = match entry {
        None | Some(StepInputDef::Whole { .. }) => return value.clone(),
        Some(StepInputDef::None { .. }) => return FlowValue::Text(String::new()),
        Some(StepInputDef::SelectedFields { fields, .. }) => fields,
    };
    let Some(object) = structured(value) else {
        return FlowValue::Text(String::new());
    };
    let picked: Map<String, Value> = (object.iter())
        .filter(|(key, _)| fields.iter().any(|f| f.trim() == key.as_str()))
        .map(|(key, field)| (key.clone(), field.clone()))
        .collect();
    if matches!(value, FlowValue::Text(_)) {
        FlowValue::Text(Value::Object(picked).to_string())
    } else {
        FlowValue::Json(Value::Object(picked))
    }
}

/// The fields `entry` selects that `value` does not have (every one, for a value that is not
/// structured): left out by [`take_input`] while the step still runs; for the person to see.
#[must_use]
pub fn missing_fields(entry: Option<&StepInputDef>, value: &FlowValue) -> Vec<String> {
    let (Some(StepInputDef::SelectedFields { fields, .. }), false) = (entry, value.is_skip())
    else {
        return Vec::new();
    };
    let object = structured(value);
    let has = |f: &String| object.as_ref().is_some_and(|o| o.contains_key(f.trim()));
    fields.iter().filter(|f| !has(f)).cloned().collect()
}

/// What `step` takes of what the session was asked: [`take_input`] of the brief as text. A
/// step that takes nothing of it, or some fields of a brief that is no JSON object, gets "".
#[must_use]
pub fn step_brief(step: &FlowTurnDef, brief: &str) -> String {
    let entry = step_input(step, FLOW_INPUT_SOURCE);
    match take_input(entry, &FlowValue::Text(brief.to_owned())) {
        FlowValue::Text(text) => text,
        FlowValue::Json(_) | FlowValue::Asset(_) | FlowValue::Workspace(_) | FlowValue::Skip => {
            String::new()
        }
    }
}

/// The JSON object `value` holds, or the one its text parses as.
fn structured(value: &FlowValue) -> Option<Cow<'_, Map<String, Value>>> {
    match value {
        FlowValue::Json(Value::Object(object)) => Some(Cow::Borrowed(object)),
        FlowValue::Text(text) => match serde_json::from_str(text) {
            Ok(Value::Object(object)) => Some(Cow::Owned(object)),
            Ok(_) | Err(_) => None,
        },
        FlowValue::Json(_) | FlowValue::Asset(_) | FlowValue::Workspace(_) | FlowValue::Skip => {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn entry(def: Value) -> Result<StepInputDef, serde_json::Error> {
        serde_json::from_value(def)
    }

    #[test]
    fn take_input_hands_whole_nothing_or_only_the_named_fields() -> Result<(), serde_json::Error> {
        let object = json!({ "keep": 1, "drop": "LEFT_OUT" });
        let (json, text) = (
            FlowValue::Json(object.clone()),
            FlowValue::Text(object.to_string()),
        );
        let plain = FlowValue::Text("plain LEFT_OUT".into());
        let empty = FlowValue::Text(String::new());
        let whole = entry(json!({ "mode": "whole", "source": "plan" }))?;
        let none = entry(json!({ "mode": "none", "source": "plan" }))?;
        let some = entry(json!({ "mode": "selected_fields", "source": "plan",
            "fields": ["keep", " gone "] }))?;
        let trimmed = entry(json!({ "mode": "selected_fields", "source": "plan",
            "fields": [" keep "] }))?;
        let workspace = FlowValue::Workspace(serde_json::from_value(json!({ "repo_root": "/r",
            "commit_sha": "c", "hidden_ref": "h", "diff_asset": null }))?);
        let asset = FlowValue::Asset(serde_json::from_value(
            json!({ "hash": "h", "kind": "Image",
            "mime": "image/png", "size_bytes": 1, "filename": "a.png", "producer_node": "n" }),
        )?);
        let kept = json!({ "keep": 1 });
        // (entry, value, taken, missing fields)
        for (entry, value, want, missing) in [
            (None, &json, json.clone(), &[][..]),
            (Some(&whole), &plain, plain.clone(), &[]),
            (Some(&none), &json, empty.clone(), &[]),
            (Some(&none), &FlowValue::Skip, FlowValue::Skip, &[]),
            (Some(&some), &FlowValue::Skip, FlowValue::Skip, &[]),
            (Some(&none), &workspace, empty.clone(), &[]),
            (Some(&some), &asset, empty.clone(), &["keep", " gone "]),
            (Some(&some), &workspace, empty.clone(), &["keep", " gone "]),
            (Some(&trimmed), &json, FlowValue::Json(kept.clone()), &[]),
            (
                Some(&some),
                &json,
                FlowValue::Json(kept.clone()),
                &[" gone "],
            ),
            (
                Some(&some),
                &text,
                FlowValue::Text(kept.to_string()),
                &[" gone "],
            ),
            (Some(&some), &plain, empty.clone(), &["keep", " gone "]),
            (
                Some(&some),
                &FlowValue::Json(json!([1])),
                empty,
                &["keep", " gone "],
            ),
        ] {
            let got = take_input(entry, value);
            assert_eq!(got, want, "{entry:?} of {value:?}");
            assert_eq!(
                missing_fields(entry, value),
                missing,
                "{entry:?} of {value:?}"
            );
            if entry.is_some_and(|e| !matches!(e, StepInputDef::Whole { .. })) {
                assert!(!format!("{got:?}").contains("LEFT_OUT"), "{got:?}");
            }
        }
        // The brief: whole unless the step narrows `input`; an entry for another source is not it.
        let step = |inputs: Value| -> Result<FlowTurnDef, serde_json::Error> {
            serde_json::from_value(json!({ "id": "s", "order_index": 1, "title": "S",
                "description": "", "inputs": inputs }))
        };
        let brief = r#"{"goal":"g","secret":"LEFT_OUT"}"#;
        let input = |mode: &str| {
            json!({ "mode": mode, "source": FLOW_INPUT_SOURCE,
            "fields": ["goal"] })
        };
        for (inputs, given, want) in [
            (Value::Null, brief, brief),
            (json!([{ "mode": "none", "source": "plan" }]), brief, brief),
            (json!([input("whole")]), brief, brief),
            (json!([input("none")]), brief, ""),
            (json!([input("selected_fields")]), brief, r#"{"goal":"g"}"#),
            (json!([input("selected_fields")]), "Fix the bug", ""),
        ] {
            assert_eq!(step_brief(&step(inputs.clone())?, given), want, "{inputs}");
        }
        Ok(())
    }
}
