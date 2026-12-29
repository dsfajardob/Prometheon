//! Part styles and slots.

use std::collections::BTreeMap;

use flow_contracts::ThemePackTouch;
use serde_json::{Map, Value};

use crate::theme_contract::{PartSpec, ThemeContract};

use super::walk::{Place, Walk};
use super::{At, R, invalid, object};

impl<'a> Walk<'a> {
    pub(super) fn parts(&mut self, parts: &Map<String, Value>, at: &At) -> R<()> {
        let c = self.c;
        for (i, (name, entry)) in parts.iter().enumerate() {
            let here = at.key(name, i);
            let (name, part) = match c.parts.get_key_value(name) {
                Some(found) => found,
                None => match c
                    .aliases
                    .parts
                    .get(name)
                    .and_then(|canon| c.parts.get_key_value(canon))
                {
                    Some(found) => {
                        self.notes.alias(&here, found.0);
                        found
                    }
                    None => {
                        self.notes.unknown(&here);
                        continue;
                    }
                },
            };
            let entry = object(entry, &here)?;
            if part.surface.is_some() && !c.guarded.part_styles {
                // Drawn inside a guarded surface, which takes no part style of a theme:
                // checked as if it did, then left out.
                let applied = self.notes.applied.clone();
                self.part_entry(name, part, entry, &here)?;
                self.notes.applied = applied;
                self.notes.ignore(&here);
                continue;
            }
            self.part_entry(name, part, entry, &here)?;
        }
        Ok(())
    }

    pub(super) fn part_entry(
        &mut self,
        name: &str,
        part: &'a PartSpec,
        entry: &Map<String, Value>,
        at: &At,
    ) -> R<()> {
        let c = self.c;
        let place = |state, dim| Place { state, dim };
        for (i, (key, v)) in entry.iter().enumerate() {
            let here = at.key(key, i);
            if key == "base" {
                self.block(name, part, v, &here, place(None, None))?;
            } else if part.states.iter().any(|s| s == key) {
                self.block(name, part, v, &here, place(Some(key), None))?;
            } else if let Some(values) = part.dimension(key)
                && c.part_style.dimensions.iter().any(|d| d == key)
            {
                for (j, (value, sub)) in object(v, &here)?.iter().enumerate() {
                    let at_v = here.key(value, j);
                    if !values.iter().any(|x| x == value) {
                        self.notes.unknown(&at_v);
                        continue;
                    }
                    for (k, (state, block)) in object(sub, &at_v)?.iter().enumerate() {
                        let at_s = at_v.key(state, k);
                        let state = if state == "base" {
                            None
                        } else if part.states.iter().any(|s| s == state) {
                            Some(state.as_str())
                        } else {
                            self.notes.unknown(&at_s);
                            continue;
                        };
                        self.block(name, part, block, &at_s, place(state, Some((key, value))))?;
                    }
                }
            } else {
                self.notes.unknown(&here);
            }
        }
        Ok(())
    }

    pub(super) fn block(
        &mut self,
        name: &str,
        part: &'a PartSpec,
        v: &Value,
        at: &At,
        place: Place<'_>,
    ) -> R<()> {
        let map = object(v, at)?;
        self.part_flags = Some(&part.flags);
        self.custom_ok = true;
        let checked = self.block_properties(name, part, map, at, place);
        self.part_flags = None;
        self.custom_ok = false;
        checked
    }

    pub(super) fn block_properties(
        &mut self,
        name: &str,
        part: &PartSpec,
        map: &Map<String, Value>,
        at: &At,
        place: Place<'_>,
    ) -> R<()> {
        let c = self.c;
        let in_states =
            |states: &[String]| place.state.is_some_and(|s| states.iter().any(|x| x == s));
        for (i, (key, v)) in map.iter().enumerate() {
            let here = at.key(key, i);
            if key.starts_with('-')
                || key.contains([
                    '&', ':', '@', '.', '[', ']', '>', '+', '~', '*', '#', '(', ')', ',', ' ', '!',
                ])
            {
                return Err(invalid(
                    &here,
                    "A style block holds the contract's properties only: no selector, at-rule or custom property.",
                ));
            }
            if c.part_style.refused.iter().any(|r| r == key) {
                return Err(invalid(
                    &here,
                    "The style language never sets this property.",
                ));
            }
            let kept = if let Some(property) = c.part_style.properties.get(key) {
                if let Some(flag) = &property.flag
                    && !part.flags.contains(flag)
                {
                    return Err(invalid(
                        &here,
                        "This part does not take this property: it lacks the flag for it.",
                    ));
                }
                if !property.states.is_empty() && !in_states(&property.states) {
                    return Err(invalid(
                        &here,
                        "This property is set only in the states the contract names for it.",
                    ));
                }
                self.value(property, v, &here)?
            } else if let Some(effect) = c.effects.get(key) {
                // Without the flag, the state of `or_state` opens the effect, and only to the
                // parts of `or_state_parts` where the contract lists them.
                let opened = effect
                    .or_state
                    .as_deref()
                    .is_some_and(|s| place.state == Some(s))
                    && or_state_parts(c, key).is_none_or(|parts| parts.contains(&name));
                let flagged = part.flags.contains(&effect.flag) || opened;
                if !flagged {
                    return Err(invalid(
                        &here,
                        "This part does not take this effect: it lacks the flag for it.",
                    ));
                }
                if !effect.states.is_empty() && !in_states(&effect.states) {
                    return Err(invalid(
                        &here,
                        "This effect is set only in the states the contract names for it.",
                    ));
                }
                if !effect.parts.is_empty() && !effect.parts.iter().any(|p| p == name) {
                    return Err(invalid(
                        &here,
                        "Only the parts the contract names take this effect.",
                    ));
                }
                if effect.never.iter().any(|p| p == name) {
                    return Err(invalid(&here, "This part never takes this effect."));
                }
                if let Some(only) = part.only.get(key)
                    && !in_place(only, place)
                {
                    return Err(invalid(
                        &here,
                        "This part takes this effect only in the places the contract names.",
                    ));
                }
                self.value(&effect.value, v, &here)?
            } else {
                self.notes.unknown.push(here.text());
                false
            };
            if kept {
                self.notes.apply(ThemePackTouch::Parts);
            } else {
                self.notes.drop(&here);
            }
        }
        Ok(())
    }

    pub(super) fn slots(&mut self, slots: &Map<String, Value>, at: &At) -> R<()> {
        let c = self.c;
        for (i, (name, v)) in slots.iter().enumerate() {
            let here = at.key(name, i);
            let (name, slot) = match c.slots.get_key_value(name) {
                Some(found) => found,
                None => match c
                    .aliases
                    .slots
                    .get(name)
                    .and_then(|canon| c.slots.get_key_value(canon))
                {
                    Some(found) => {
                        self.notes.alias(&here, found.0);
                        found
                    }
                    None => {
                        self.notes.unknown(&here);
                        continue;
                    }
                },
            };
            let kept = self.value(&slot.value, v, &here)?;
            if slot.guarded && !c.guarded.slots.contains(name) {
                // A guarded surface keeps the built-in arrangement: checked, then left out.
                self.notes.ignore(&here);
                continue;
            }
            if kept {
                self.notes.apply(ThemePackTouch::Layout);
            } else {
                self.notes.drop(&here);
            }
        }
        Ok(())
    }
}

/// The parts the state of an effect's `or_state` opens it to (`or_state_parts`); `None`
/// where the contract does not narrow it.
pub(super) fn or_state_parts<'c>(c: &'c ThemeContract, effect: &str) -> Option<Vec<&'c str>> {
    c.raw
        .get("effects")?
        .get(effect)?
        .get("or_state_parts")?
        .as_array()
        .map(|parts| parts.iter().filter_map(Value::as_str).collect())
}

pub(super) fn in_place(only: &BTreeMap<String, Vec<String>>, place: Place<'_>) -> bool {
    only.iter().any(|(dimension, values)| {
        if dimension == "state" {
            place.state.is_some_and(|s| values.iter().any(|v| v == s))
        } else {
            place
                .dim
                .is_some_and(|(d, v)| d == dimension && values.iter().any(|x| x == v))
        }
    })
}
