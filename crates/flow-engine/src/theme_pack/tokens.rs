//! theme.json at the top, the theme's own tokens and the token blocks.

use std::collections::BTreeMap;

use flow_contracts::{ThemePackTouch, ThemeSizeUnit};
use serde_json::{Map, Value};

use crate::theme_contract::ThemeContract;

use super::walk::{CustomToken, CustomValue, Walk, mode_of};
use super::{At, R, invalid, is_pack_name, object, too_large};

impl Walk<'_> {
    pub(super) fn theme(&mut self, theme: &Map<String, Value>) -> R<()> {
        let root = At::root(&self.theme_file);
        for (i, (key, v)) in theme.iter().enumerate() {
            let at = root.key(key, i);
            match key.as_str() {
                "tokens" => self.tokens(object(v, &at)?, &at)?,
                "parts" => self.parts(object(v, &at)?, &at)?,
                "slots" => self.slots(object(v, &at)?, &at)?,
                "graph" => self.graph(object(v, &at)?, &at)?,
                "terminal" => self.terminal(object(v, &at)?, &at)?,
                "art" => self.art(object(v, &at)?, &at)?,
                "sprites" => self.sprites(object(v, &at)?, &at)?,
                "annotations" => self.annotations(object(v, &at)?, &at)?,
                "sounds" => self.sounds(object(v, &at)?, &at)?,
                _ => self.notes.unknown(&at),
            }
        }
        Ok(())
    }

    /// The theme's own tokens, read before anything that may refer to them. Names first,
    /// then values, so a custom color may refer to one given later. A value that names
    /// something this core does not know is left out, and so, in turn, is one that stands on a
    /// token left with no value in a mode it is read in. A block for a mode the pack does not
    /// have is refused: nothing would check or draw it.
    pub(super) fn custom_tokens(&mut self, theme: &Map<String, Value>) -> R<()> {
        let c = self.c;
        let Some(tokens) = theme.get("tokens").and_then(Value::as_object) else {
            return Ok(());
        };
        let root = At::root(&self.theme_file).field("tokens");
        for (i, (block, groups)) in tokens.iter().enumerate() {
            let at_b = root.key(block, i);
            if mode_of(block).is_some_and(|m| !self.modes.contains(&m)) {
                return Err(invalid(
                    &at_b,
                    "The pack does not have this mode: name it in modes, or leave the block out.",
                ));
            }
            let Some(custom) = groups.get("custom") else {
                continue;
            };
            if !c.token_blocks.contains(block) {
                continue;
            }
            let at_c = at_b.field("custom");
            for (j, (group, names)) in object(custom, &at_c)?.iter().enumerate() {
                let at_g = at_c.key(group, j);
                if !c.custom_tokens.groups.contains_key(group) {
                    self.notes.unknown(&at_g);
                    continue;
                }
                for (k, (name, v)) in object(names, &at_g)?.iter().enumerate() {
                    let at = at_g.key(name, k);
                    if !is_pack_name(name) {
                        return Err(invalid(
                            &at,
                            "A custom token's name is a pack name: a lowercase letter, then lowercase letters, digits, - or _.",
                        ));
                    }
                    let one = CustomValue {
                        block: block.clone(),
                        at,
                        value: v.clone(),
                        kept: true,
                    };
                    match self.custom.get_mut(name) {
                        Some(t) if t.group != *group => {
                            return Err(invalid(
                                &one.at,
                                "A custom token's name is given once, whatever its group.",
                            ));
                        }
                        Some(t) => t.values.push(one),
                        None => {
                            self.custom.insert(
                                name.clone(),
                                CustomToken {
                                    group: group.clone(),
                                    values: vec![one],
                                },
                            );
                        }
                    }
                }
            }
        }
        if self.custom.len() > c.custom_tokens.max {
            return Err(too_large(
                root.text(),
                self.custom.len() as u64,
                c.custom_tokens.max as u64,
                ThemeSizeUnit::Entries,
            ));
        }
        // Left out until nothing changes: each round that changes leaves out one value or
        // more, so the rounds end. Their notes are taken back, and the last round is read
        // again for its notes.
        loop {
            let mark = self.notes.mark();
            let changed = self.custom_round(false);
            self.notes.rewind(mark);
            if !changed? {
                break;
            }
        }
        self.custom_round(true).map(|_| ())
    }

    /// One round over the values of the theme's own tokens. Without `record`, a value that
    /// does not hold is marked left out, and the answer is whether one was; with it, each
    /// value is counted or left out of what is returned.
    fn custom_round(&mut self, record: bool) -> R<bool> {
        let c = self.c;
        let values: Vec<(String, usize, String, String, At, Value, bool)> = self
            .custom
            .iter()
            .flat_map(|(name, t)| {
                t.values.iter().enumerate().map(|(i, v)| {
                    let one = (v.block.clone(), v.at.clone(), v.value.clone(), v.kept);
                    (name.clone(), i, t.group.clone(), one.0, one.1, one.2, one.3)
                })
            })
            .collect();
        let mut changed = false;
        for (name, index, group, block, at, v, kept) in values {
            let Some(spec) = c.custom_tokens.groups.get(&group) else {
                continue;
            };
            if !kept && !record {
                continue;
            }
            self.mode = mode_of(&block);
            let read = self.value_once(spec, &v, &at);
            self.mode = None;
            let holds = read? && kept;
            if record {
                if holds {
                    self.notes.apply(ThemePackTouch::Tokens);
                } else {
                    self.notes.drop(&at);
                }
            } else if !holds
                && let Some(one) = self
                    .custom
                    .get_mut(&name)
                    .and_then(|t| t.values.get_mut(index))
            {
                one.kept = false;
                changed = true;
            }
        }
        Ok(changed)
    }

    pub(super) fn tokens(&mut self, blocks: &Map<String, Value>, at: &At) -> R<()> {
        let c = self.c;
        for (i, (block, groups)) in blocks.iter().enumerate() {
            let at_b = at.key(block, i);
            if !c.token_blocks.contains(block) {
                self.notes.unknown(&at_b);
                continue;
            }
            self.mode = mode_of(block);
            let read = self.token_block(object(groups, &at_b)?, &at_b);
            self.mode = None;
            read?;
        }
        Ok(())
    }

    fn token_block(&mut self, groups: &Map<String, Value>, at_b: &At) -> R<()> {
        let c = self.c;
        for (j, (group, keys)) in groups.iter().enumerate() {
            let at_g = at_b.key(group, j);
            if group == "custom" {
                continue;
            }
            let Some(specs) = c.tokens.get(group) else {
                self.notes.unknown(&at_g);
                continue;
            };
            for (k, (key, v)) in object(keys, &at_g)?.iter().enumerate() {
                let at_k = at_g.key(key, k);
                let spec = match specs.get(key) {
                    Some(spec) => spec,
                    None => match alias_of(&c.aliases.tokens, group, key)
                        .and_then(|canon| specs.get_key_value(canon))
                    {
                        Some((canon, spec)) => {
                            self.notes.alias(&at_k, canon);
                            spec
                        }
                        None => {
                            self.notes.unknown(&at_k);
                            continue;
                        }
                    },
                };
                let kept = if group == "font" {
                    self.font(v, &at_k).map(|()| true)?
                } else {
                    self.value(&spec.field, v, &at_k)?
                };
                if !kept {
                    self.notes.drop(&at_k);
                } else if group == "font" {
                    self.notes.apply(ThemePackTouch::Fonts);
                } else {
                    self.notes.apply(ThemePackTouch::Tokens);
                }
            }
        }
        Ok(())
    }
}

/// The name of today for an old token name, written `group.key` or `key` in the contract.
pub(super) fn alias_of<'m>(
    aliases: &'m BTreeMap<String, String>,
    group: &str,
    key: &str,
) -> Option<&'m str> {
    aliases
        .get(&format!("{group}.{key}"))
        .or_else(|| aliases.get(key))
        .map(|canon| canon.rsplit('.').next().unwrap_or(canon))
}

/// The key of today for a reference to an old token of `group` (`aliases.references`): the
/// alias is written `<group>.<old key>` to `<group>.<key>`, both in one group, and the key of
/// today must be a token of the contract.
pub(super) fn token_alias<'c>(c: &'c ThemeContract, group: &str, key: &str) -> Option<&'c str> {
    c.aliases
        .tokens
        .get(&format!("{group}.{key}"))
        .and_then(|to| to.strip_prefix(group)?.strip_prefix('.'))
        .filter(|canon| c.token(group, canon).is_some())
}
