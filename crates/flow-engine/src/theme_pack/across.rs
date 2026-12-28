//! The rules that look across values: reference cycles, the scrim's alpha, compact spacing,
//! the meter zones and the axes a font declares.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use crate::theme_compile::ModeValues;
use crate::theme_contract::ThemeContract;
use crate::theme_contrast::{ContrastInput, ContrastReport, check_contrast};
use crate::theme_values::{Bounds, Color, Length, LengthUnit, RefGroup, number_from_json};

use super::{AssetFacts, At, R, invalid, number_at, number_of, out_of_bounds};

/// Which way a number slot is held against another (`at_most`, `at_least` on a slot).
#[derive(Clone, Copy)]
pub(super) enum Zone {
    AtMost,
    AtLeast,
}

/// The number slots the contract holds against another slot, as it writes them on the slot
/// (`at_most` and `at_least` name the other slot; the `at_most` of a token group is a map,
/// read by [`Across::at_most`]).
pub(super) fn slot_orders(c: &ThemeContract) -> Vec<(String, Zone, String)> {
    let Some(slots) = c.raw.get("slots").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut orders = Vec::new();
    for (name, slot) in slots {
        for (key, zone) in [("at_most", Zone::AtMost), ("at_least", Zone::AtLeast)] {
            if let Some(other) = slot.get(key).and_then(Value::as_str) {
                orders.push((name.clone(), zone, other.to_owned()));
            }
        }
    }
    orders
}

/// The font role a role is set in when the theme and base both leave it out (`follows`).
pub(super) fn follows(c: &ThemeContract, role: &str) -> Option<String> {
    c.raw
        .pointer("/tokens/font")
        .and_then(|roles| roles.get(role))
        .and_then(|spec| spec.get("follows"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// The blocks a mode reads, the mode's own first.
pub(super) fn blocks_of(mode: &str) -> [&str; 2] {
    [mode, "shared"]
}

pub(super) fn token_in<'t>(
    theme: &'t Value,
    block: &str,
    group: &str,
    key: &str,
) -> Option<&'t Value> {
    theme.get("tokens")?.get(block)?.get(group)?.get(key)
}

pub(super) fn custom_in<'t>(theme: &'t Value, block: &str, name: &str) -> Option<&'t Value> {
    theme
        .get("tokens")?
        .get(block)?
        .get("custom")?
        .get("color")?
        .get(name)
}

/// A color token or a custom color, as the cycle check follows them.
#[derive(Clone, PartialEq, Eq)]
pub(super) enum ColorNode {
    Token(String),
    Custom(String),
}

pub(super) struct Across<'a> {
    pub(super) c: &'a ThemeContract,
    pub(super) theme: &'a Value,
    pub(super) base: &'a Value,
    pub(super) file: &'a str,
    pub(super) modes: Vec<&'static str>,
}

impl Across<'_> {
    pub(super) fn token_path(&self, block: &str, group: &str, key: &str) -> At {
        At::root(self.file)
            .field("tokens")
            .field(block)
            .field(group)
            .field(key)
    }

    /// The value of a token in a mode, with its path when the pack sets it.
    pub(super) fn token(&self, mode: &str, group: &str, key: &str) -> Option<(Option<At>, &Value)> {
        for block in blocks_of(mode) {
            if let Some(v) = token_in(self.theme, block, group, key) {
                return Some((Some(self.token_path(block, group, key)), v));
            }
        }
        blocks_of(mode)
            .into_iter()
            .find_map(|block| token_in(self.base, block, group, key))
            .map(|v| (None, v))
    }

    pub(super) fn color(&self, mode: &str, node: &ColorNode) -> Option<(Option<At>, &Value)> {
        match node {
            ColorNode::Token(key) => self.token(mode, "color", key),
            ColorNode::Custom(name) => blocks_of(mode).into_iter().find_map(|block| {
                custom_in(self.theme, block, name).map(|v| {
                    let at = At::root(self.file)
                        .field("tokens")
                        .field(block)
                        .field("custom")
                        .field("color")
                        .field(name);
                    (Some(at), v)
                })
            }),
        }
    }

    pub(super) fn next(color: &Color) -> Option<(ColorNode, Option<f64>)> {
        match color {
            Color::Oklch(_) => None,
            Color::Ref { token, alpha } => {
                let node = match token.group() {
                    RefGroup::Color => ColorNode::Token(token.name().to_owned()),
                    RefGroup::Custom => ColorNode::Custom(token.name().to_owned()),
                };
                Some((node, alpha.map(|a| a.to_f64())))
            }
        }
    }

    pub(super) fn pack_colors(&self, mode: &str) -> Vec<ColorNode> {
        let mut nodes = Vec::new();
        for block in blocks_of(mode) {
            let tokens = self.theme.get("tokens").and_then(|t| t.get(block));
            if let Some(colors) = tokens
                .and_then(|t| t.get("color"))
                .and_then(Value::as_object)
            {
                nodes.extend(colors.keys().map(|k| ColorNode::Token(k.clone())));
            }
            if let Some(custom) = tokens
                .and_then(|t| t.get("custom"))
                .and_then(|c| c.get("color"))
                .and_then(Value::as_object)
            {
                nodes.extend(custom.keys().map(|k| ColorNode::Custom(k.clone())));
            }
        }
        nodes
    }

    /// No color refers to itself through other colors, in either mode.
    pub(super) fn color_cycles(&self) -> R<()> {
        for mode in &self.modes {
            for start in self.pack_colors(mode) {
                let mut chain: Vec<(ColorNode, Option<At>)> = Vec::new();
                let mut node = start;
                loop {
                    if let Some(at) = chain.iter().position(|(n, _)| *n == node) {
                        let cycle = chain.get(at..).unwrap_or_default();
                        if let Some(path) = cycle.iter().find_map(|(_, p)| p.clone()) {
                            return Err(invalid(
                                &path,
                                "It refers to itself through other color tokens.",
                            ));
                        }
                        break;
                    }
                    let Some((path, value)) = self.color(mode, &node) else {
                        break;
                    };
                    let Some(next) = value
                        .as_str()
                        .and_then(|t| Color::parse(t).ok())
                        .as_ref()
                        .and_then(Self::next)
                    else {
                        break;
                    };
                    chain.push((node, path));
                    node = next.0;
                }
            }
        }
        Ok(())
    }

    /// A color token with alpha bounds (the scrim) keeps them in each mode, through every
    /// reference: the alphas along the way multiply.
    pub(super) fn alphas(&self) -> R<()> {
        let Some(colors) = self.c.tokens.get("color") else {
            return Ok(());
        };
        for (key, spec) in colors {
            let Some((low, high)) = spec.field.alpha else {
                continue;
            };
            for mode in &self.modes {
                let mut node = ColorNode::Token(key.clone());
                let mut alpha = 1.0;
                let mut first: Option<At> = None;
                let mut resolved = false;
                for _ in 0..256 {
                    let Some((path, value)) = self.color(mode, &node) else {
                        break;
                    };
                    first = first.or(path);
                    match value.as_str().and_then(|t| Color::parse(t).ok()) {
                        Some(Color::Oklch(o)) => {
                            alpha *= o.alpha.to_f64();
                            resolved = true;
                            break;
                        }
                        Some(color @ Color::Ref { .. }) => {
                            let Some((next, step)) = Self::next(&color) else {
                                break;
                            };
                            alpha *= step.unwrap_or(1.0);
                            node = next;
                        }
                        None => break,
                    }
                }
                let Some(path) = first else { continue };
                if !resolved {
                    // A chain the pack writes into must end in a color it can hold to its
                    // bounds; one that does not is refused, never let through.
                    return Err(invalid(
                        &path,
                        "It refers to a color that has no value in this mode.",
                    ));
                }
                if alpha < low - 1e-9 || alpha > high + 1e-9 {
                    return Err(out_of_bounds(&path, low, high, false));
                }
            }
        }
        Ok(())
    }

    /// `token_groups.<group>.at_most`: a token may not pass another of its group (compact
    /// spacing is never wider than comfortable).
    pub(super) fn at_most(&self) -> R<()> {
        let Some(groups) = self.c.raw.get("token_groups").and_then(Value::as_object) else {
            return Ok(());
        };
        for (group, rules) in groups {
            let Some(rules) = rules.get("at_most").and_then(Value::as_object) else {
                continue;
            };
            for (lesser, greater) in rules {
                let Some(greater) = greater.as_str() else {
                    continue;
                };
                for mode in &self.modes {
                    let (Some((lp, lv)), Some((gp, gv))) = (
                        self.token(mode, group, lesser),
                        self.token(mode, group, greater),
                    ) else {
                        continue;
                    };
                    let Some(path) = lp.or(gp) else { continue };
                    let read = |v: &Value| -> Option<f64> {
                        let unit = match self.c.token(group, lesser)?.field.unit.as_deref() {
                            Some("rem") => LengthUnit::Rem,
                            Some("%") => LengthUnit::Percent,
                            Some(_) | None => LengthUnit::Px,
                        };
                        let any = Bounds::new(f64::NEG_INFINITY, f64::INFINITY);
                        Length::from_json(v, unit, any)
                            .map(|l| l.value.to_f64())
                            .or_else(|_| number_from_json(v, any).map(|n| n.to_f64()))
                            .ok()
                    };
                    if let (Some(l), Some(g)) = (read(lv), read(gv))
                        && l > g
                    {
                        return Err(invalid(
                            &path,
                            &format!("{lesser} may not be more than {greater}."),
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    /// The order of number slots (`at_most`, `at_least`): the meter's critical zone is not
    /// above its low zone, its good zone not under it. Each value is the theme's, else base's,
    /// else the default, read as the slot check read it, so a number written as text meets the
    /// rule, and one the rule cannot read is refused.
    pub(super) fn zones(&self) -> R<()> {
        let slots = At::root(self.file).field("slots");
        let value = |name: &str| -> R<(Option<At>, Option<f64>)> {
            if let Some(v) = self.theme.get("slots").and_then(|s| s.get(name)) {
                let at = slots.field(name);
                let n = number_at(v, &at)?;
                return Ok((Some(at), Some(n)));
            }
            let base = self
                .base
                .get("slots")
                .and_then(|s| s.get(name))
                .and_then(number_of);
            let default = self
                .c
                .slots
                .get(name)
                .and_then(|s| s.value.default.as_ref())
                .and_then(number_of);
            Ok((None, base.or(default)))
        };
        for (name, zone, other) in slot_orders(self.c) {
            let ((path, v), (other_path, o)) = (value(&name)?, value(&other)?);
            let (Some(v), Some(o), Some(path)) = (v, o, path.or(other_path)) else {
                continue;
            };
            let broken = match zone {
                Zone::AtMost => v > o,
                Zone::AtLeast => v < o,
            };
            if broken {
                let reason = match zone {
                    Zone::AtMost => format!("{name} may not be above {other}."),
                    Zone::AtLeast => format!("{name} may not be under {other}."),
                };
                return Err(invalid(&path, &reason));
            }
        }
        Ok(())
    }

    /// The role a font role is set in: its reference, or the role it follows (`follows`) when
    /// the theme and base both leave it out.
    pub(super) fn font_target(
        &self,
        mode: &str,
        role: &str,
    ) -> (Option<At>, Option<String>, Vec<String>) {
        match self.token(mode, "font", role) {
            Some((path, Value::String(t))) => {
                let target = t
                    .trim()
                    .strip_prefix("{font.")
                    .and_then(|r| r.strip_suffix('}'))
                    .map(str::to_owned);
                (path, target, Vec::new())
            }
            Some((path, value)) => {
                let faces = value
                    .get("faces")
                    .and_then(Value::as_array)
                    .map(|faces| {
                        faces
                            .iter()
                            .filter_map(|f| f.get("asset").and_then(Value::as_str))
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                (path, None, faces)
            }
            None => (None, follows(self.c, role), Vec::new()),
        }
    }

    /// No font role refers to itself through other roles, counting the role a role left out
    /// follows; and a role's variation names only axes its font files declare.
    pub(super) fn fonts(&self, assets: &BTreeMap<String, AssetFacts>) -> R<()> {
        let Some(roles) = self.c.tokens.get("font") else {
            return Ok(());
        };
        for mode in &self.modes {
            let mut declared: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
            for role in roles.keys() {
                let mut chain: Vec<(String, Option<At>)> = Vec::new();
                let mut current = role.clone();
                loop {
                    if let Some(at) = chain.iter().position(|(r, _)| *r == current) {
                        let cycle = chain.get(at..).unwrap_or_default();
                        if let Some(path) = cycle.iter().find_map(|(_, p)| p.clone()) {
                            return Err(invalid(
                                &path,
                                "It refers to itself through other font roles.",
                            ));
                        }
                        break;
                    }
                    let (path, target, faces) = self.font_target(mode, &current);
                    chain.push((current, path));
                    match target {
                        Some(next) => current = next,
                        None => {
                            let axes = faces
                                .iter()
                                .filter_map(|f| assets.get(f))
                                .flat_map(|facts| facts.axes.iter().map(String::as_str))
                                .collect();
                            declared.insert(role.as_str(), axes);
                            break;
                        }
                    }
                }
            }
            for block in blocks_of(mode) {
                let Some(variations) = self
                    .theme
                    .get("tokens")
                    .and_then(|t| t.get(block))
                    .and_then(|b| b.get("font-variation"))
                    .and_then(Value::as_object)
                else {
                    continue;
                };
                for (role, axes) in variations {
                    let Some(axes) = axes.as_object() else {
                        continue;
                    };
                    let known = declared.get(role.as_str());
                    for axis in axes.keys() {
                        if !known.is_some_and(|k| k.contains(axis.as_str())) {
                            let at = self.token_path(block, "font-variation", role).field(axis);
                            return Err(invalid(
                                &at,
                                "The manifest declares no such axis for the font of this role.",
                            ));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Contrast floors (ENGINE-06): evaluates every contract pair, derived part-style pair,
    /// backdrop/picture and advisory pair across every mode of the pack.
    pub(super) fn contrast(&self) -> R<ContrastReport> {
        let empty = Map::new();
        let base = self.base.as_object().unwrap_or(&empty);
        let theme = self.theme.as_object().unwrap_or(&empty);
        let modes: Vec<ModeValues> = self
            .modes
            .iter()
            .map(|m| ModeValues::new(self.c, base, theme, m))
            .collect();
        check_contrast(&ContrastInput {
            contract: self.c,
            modes: &modes,
            base,
            theme,
            pictures: None,
        })
    }
}
