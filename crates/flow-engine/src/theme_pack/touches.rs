//! What a pack changes, by the tests of the contract (`touches.found_by`).

use std::collections::BTreeSet;

use flow_contracts::{ThemePackManifest, ThemePackTouch};
use serde_json::Value;

use crate::theme_contract::ThemeContract;

use super::kind_name;

/// Every touch, in the order the report lists layers.
pub(super) const TOUCHES: [ThemePackTouch; 10] = [
    ThemePackTouch::Tokens,
    ThemePackTouch::Fonts,
    ThemePackTouch::Icons,
    ThemePackTouch::Parts,
    ThemePackTouch::Layout,
    ThemePackTouch::Graph,
    ThemePackTouch::Terminal,
    ThemePackTouch::Images,
    ThemePackTouch::Sounds,
    ThemePackTouch::RawCss,
];

/// What the pack changes, by the tests the contract hands in (`touches.found_by.tests`): a
/// touch is found when one of its terms holds. The terms look at the files as the author wrote
/// them, so a name this core does not know counts as well. A touch the contract gives no test
/// for, or a name this core has no touch for, is never found.
pub(super) fn found_touches(
    c: &ThemeContract,
    raw_manifest: &Value,
    manifest: &ThemePackManifest,
    theme: &Value,
) -> BTreeSet<ThemePackTouch> {
    let Some(tests) = c
        .raw
        .pointer("/touches/found_by/tests")
        .and_then(Value::as_object)
    else {
        return BTreeSet::new();
    };
    tests
        .iter()
        .filter_map(|(name, terms)| {
            let touch: ThemePackTouch = serde_json::from_value(Value::String(name.clone())).ok()?;
            let found = terms.as_array().is_some_and(|terms| {
                terms
                    .iter()
                    .any(|term| holds(term, raw_manifest, manifest, theme))
            });
            found.then_some(touch)
        })
        .collect()
}

/// One term (`touches.found_by.terms`): a pointer into theme.json less its `except`, a field
/// of the manifest, or a kind of asset the manifest lists.
fn holds(term: &Value, raw_manifest: &Value, manifest: &ThemePackManifest, theme: &Value) -> bool {
    if let Some(pointer) = term.get("theme").and_then(Value::as_str) {
        let except: Vec<Vec<String>> = term
            .get("except")
            .and_then(Value::as_array)
            .map(|e| e.iter().filter_map(Value::as_str).map(segments).collect())
            .unwrap_or_default();
        return reaches(theme, &segments(pointer), &mut Vec::new(), &except);
    }
    if let Some(field) = term.get("manifest").and_then(Value::as_str) {
        return raw_manifest.get(field).is_some_and(|v| !v.is_null());
    }
    if let Some(kind) = term.get("asset_kind").and_then(Value::as_str) {
        return manifest.assets.iter().any(|a| kind_name(a.kind) == kind);
    }
    false
}

/// The parts of a JSON pointer, unescaped.
fn segments(pointer: &str) -> Vec<String> {
    pointer
        .split('/')
        .skip(1)
        .map(|s| s.replace("~1", "/").replace("~0", "~"))
        .collect()
}

/// Whether the pointer, in which `*` stands for any key or index, reaches a value that no
/// pointer of `except` reaches as well.
fn reaches(value: &Value, rest: &[String], path: &mut Vec<String>, except: &[Vec<String>]) -> bool {
    let Some((first, rest)) = rest.split_first() else {
        return !except.iter().any(|e| fits(e, path));
    };
    let mut go = |key: String, next: &Value| {
        path.push(key);
        let found = reaches(next, rest, path, except);
        path.pop();
        found
    };
    match value {
        Value::Object(map) if first == "*" => map.iter().any(|(k, v)| go(k.clone(), v)),
        Value::Object(map) => map.get(first).is_some_and(|v| go(first.clone(), v)),
        Value::Array(items) if first == "*" => {
            items.iter().enumerate().any(|(i, v)| go(i.to_string(), v))
        }
        Value::Array(items) => first
            .parse::<usize>()
            .ok()
            .and_then(|i| items.get(i))
            .is_some_and(|v| go(first.clone(), v)),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => false,
    }
}

/// Whether a pointer with `*` reaches this very place.
fn fits(pattern: &[String], path: &[String]) -> bool {
    pattern.len() == path.len()
        && pattern
            .iter()
            .zip(path)
            .all(|(want, got)| want == "*" || want == got)
}
