//! The secret scan of a document, and what is left out of what is returned.

use serde_json::Value;

use super::{At, Notes, R, Seg, secret_in};

/// Every key and every text of a document. A key that looks like a credential is answered at
/// the path of its object, so the refusal never shows it.
pub(super) fn scan(value: &Value, at: &At) -> R<()> {
    match value {
        Value::String(s) => secret_in(&at.text(), s),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .try_for_each(|(i, x)| scan(x, &at.index(i))),
        Value::Object(map) => map.iter().enumerate().try_for_each(|(i, (key, x))| {
            secret_in(&at.text(), key)?;
            scan(x, &at.key(key, i))
        }),
        Value::Null | Value::Bool(_) | Value::Number(_) => Ok(()),
    }
}

pub(super) fn place_mut<'v>(value: &'v mut Value, segs: &[Seg]) -> Option<&'v mut Value> {
    segs.iter().try_fold(value, |current, seg| match seg {
        Seg::Key(key) => current.get_mut(key.as_str()),
        Seg::Index(index) => current.get_mut(*index),
    })
}

/// Writes each reference that named an old token with the name of today (first, while every
/// path is as written), leaves out what the walk dropped (the deepest and the last first, so
/// list indexes hold), then writes each aliased key as the name of today.
pub(super) fn clean(value: &mut Value, file: &str, notes: &Notes) {
    for (f, segs, from, to) in &notes.retargets {
        if f != file {
            continue;
        }
        if let Some(Value::String(text)) = place_mut(value, segs) {
            if text.trim() == from {
                text.clone_from(to);
            } else if from.starts_with('{') {
                *text = text.replacen(from.as_str(), to, 1);
            }
        }
    }
    let mut drops: Vec<&Vec<Seg>> = notes
        .drop
        .iter()
        .filter(|(f, _)| f == file)
        .map(|(_, segs)| segs)
        .collect();
    drops.sort();
    drops.dedup();
    for segs in drops.into_iter().rev() {
        let Some((last, parent)) = segs.split_last() else {
            continue;
        };
        match (place_mut(value, parent), last) {
            (Some(Value::Object(map)), Seg::Key(key)) => {
                map.remove(key);
            }
            (Some(Value::Array(items)), Seg::Index(index)) if *index < items.len() => {
                items.remove(*index);
            }
            _ => {}
        }
    }
    for (f, segs, name) in &notes.renames {
        let Some((Seg::Key(old), parent)) = segs.split_last() else {
            continue;
        };
        if f != file {
            continue;
        }
        if let Some(Value::Object(map)) = place_mut(value, parent)
            && let Some(moved) = map.remove(old)
            && !map.contains_key(name)
        {
            map.insert(name.clone(), moved);
        }
    }
}
