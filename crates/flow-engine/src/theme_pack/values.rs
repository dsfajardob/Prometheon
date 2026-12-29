//! The walk of the typed values: corners, colors and references, animations, shadows,
//! gradients, fonts, view boxes, assets and drawings.

use serde_json::Value;

use crate::theme_contract::FieldSpec;
use crate::theme_values::{
    AssetId, Bounds, Color, FontWeight, Gradient, Length, LengthUnit, MAX_SHADOWS, RefGroup,
    ShadowList, Time, TokenRef, ViewBox, number_from_json,
};

use super::tokens::token_alias;
use super::walk::Walk;
use super::{
    At, R, bounds, field_error, invalid, is_pack_name, items_out_of_bounds, kind_name,
    out_of_bounds, text, value_error,
};

impl Walk<'_> {
    pub(super) fn corners(&mut self, spec: &FieldSpec, v: &Value, at: &At) -> R<bool> {
        let b = bounds(spec);
        let read = |x: &Value, at: &At| {
            Length::from_json(x, LengthUnit::Px, b)
                .map(|_| ())
                .map_err(|e| field_error(e, x, at, b))
        };
        match v {
            Value::Array(items) if items.len() == 4 => {
                for (i, x) in items.iter().enumerate() {
                    read(x, &at.index(i))?;
                }
            }
            Value::Array(_) => {
                return Err(invalid(
                    at,
                    "Corners are one length, or a list of four lengths.",
                ));
            }
            Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::String(_)
            | Value::Object(_) => {
                read(v, at)?;
            }
        }
        Ok(true)
    }

    pub(super) fn color(&mut self, v: &Value, at: &At, token_only: bool) -> R<bool> {
        let color = Color::parse(text(v, at)?).map_err(|e| value_error(e, v, at))?;
        match color {
            Color::Oklch(_) if token_only => Err(invalid(
                at,
                "It is a token reference here, such as {color.primary}, never a literal color.",
            )),
            Color::Oklch(_) => Ok(true),
            Color::Ref { token, .. } => self.reference(&token, at),
        }
    }

    /// A reference to a color token or to a custom color. An old token name is read through its
    /// alias; an unknown color token is reported and its value left out; a custom name the
    /// theme does not give is the theme's own error.
    pub(super) fn reference(&mut self, token: &TokenRef, at: &At) -> R<bool> {
        let c = self.c;
        match token.group() {
            RefGroup::Color => {
                if c.token("color", token.name()).is_some() {
                    Ok(true)
                } else if let Some(canon) = token_alias(c, "color", token.name()) {
                    self.notes.retarget(
                        at,
                        format!("{{color.{}}}", token.name()),
                        format!("{{color.{canon}}}"),
                    );
                    Ok(true)
                } else {
                    self.notes.unknown.push(at.text());
                    Ok(false)
                }
            }
            RefGroup::Custom => self.custom_ref(token.name(), "color", at),
        }
    }

    pub(super) fn animation(&mut self, v: &Value, at: &At) -> R<bool> {
        let c = self.c;
        let named = |name: &Value, at: &At| match name.as_str() {
            Some(n) if c.value_types.animations.contains_key(n) => Ok(n.to_owned()),
            Some(_) | None => Err(invalid(at, "It names no animation of the contract.")),
        };
        match v {
            Value::String(_) => named(v, at).map(|_| true),
            Value::Object(map) => {
                let name_at = at.field("name");
                let name = named(
                    map.get("name")
                        .ok_or_else(|| invalid(&name_at, "It is missing."))?,
                    &name_at,
                )?;
                for (i, (key, x)) in map.iter().enumerate() {
                    let here = at.key(key, i);
                    match key.as_str() {
                        "name" => {}
                        "period" => {
                            let period = c
                                .value_types
                                .animations
                                .get(&name)
                                .and_then(|a| a.period)
                                .ok_or_else(|| invalid(&here, "This animation has no period."))?;
                            Time::from_json(x, Bounds::new(period[0], period[1]))
                                .map_err(|e| value_error(e, x, &here))?;
                        }
                        "steps" => {
                            self.value(&c.value_types.animation_steps, x, &here)?;
                        }
                        _ => self.notes.unknown(&here),
                    }
                }
                Ok(true)
            }
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => Err(invalid(
                at,
                "It is the name of an animation, or { name, period, steps }.",
            )),
        }
    }

    pub(super) fn shadow(&mut self, spec: &FieldSpec, v: &Value, at: &At) -> R<bool> {
        let layers = v
            .as_array()
            .ok_or_else(|| invalid(at, "A shadow is a list of layers."))?;
        let max = spec.max_layers.unwrap_or(MAX_SHADOWS);
        if layers.len() > max {
            return Err(items_out_of_bounds(at, 0, max));
        }
        let mut kept = true;
        for (i, layer) in layers.iter().enumerate() {
            let here = at.index(i);
            if let Some(map) = layer.as_object()
                && let Some(field) = spec.without.iter().find(|w| map.contains_key(*w))
            {
                return Err(invalid(
                    &here.field(field),
                    "This shadow takes no such field.",
                ));
            }
            let read = ShadowList::from_json(&Value::Array(vec![layer.clone()]))
                .map_err(|e| value_error(e, layer, &here))?;
            for shadow in &read.0 {
                if let Color::Ref { token, .. } = &shadow.color {
                    kept &= self.reference(token, &here.field("color"))?;
                }
            }
        }
        Ok(kept)
    }

    pub(super) fn gradient(&mut self, spec: &FieldSpec, v: &Value, at: &At) -> R<bool> {
        if spec.none && v.as_str() == Some("none") {
            return Ok(true);
        }
        let gradient = Gradient::from_json(v).map_err(|e| value_error(e, v, at))?;
        let mut kept = true;
        for (i, stop) in gradient.stops.iter().enumerate() {
            if let Color::Ref { token, .. } = &stop.color {
                kept &= self.reference(token, &at.field("stops").index(i).field("color"))?;
            }
        }
        Ok(kept)
    }

    /// A font: `{font.<role>}`, or an object of faces, local families and a fallback.
    pub(super) fn font(&mut self, v: &Value, at: &At) -> R<()> {
        let c = self.c;
        match v {
            Value::String(t) => {
                let role = t
                    .trim()
                    .strip_prefix("{font.")
                    .and_then(|r| r.strip_suffix('}'))
                    .ok_or_else(|| invalid(at, "A font is an object, or {font.<role>}."))?;
                if c.tokens.get("font").is_some_and(|g| g.contains_key(role)) {
                    Ok(())
                } else if let Some(canon) = token_alias(c, "font", role) {
                    self.notes.retarget(
                        at,
                        format!("{{font.{role}}}"),
                        format!("{{font.{canon}}}"),
                    );
                    Ok(())
                } else {
                    Err(invalid(
                        at,
                        "It names a font role the contract does not have.",
                    ))
                }
            }
            Value::Object(map) => {
                self.fields(&c.value_types.font, &[], map, at)?;
                if let Some(allowed) = self.font_fallbacks
                    && let Some(fallback) = map.get("fallback").and_then(Value::as_str)
                    && !allowed.iter().any(|a| a == fallback)
                {
                    return Err(invalid(
                        &at.field("fallback"),
                        "This font takes only the fallbacks the contract names for it.",
                    ));
                }
                Ok(())
            }
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => {
                Err(invalid(at, "A font is an object, or {font.<role>}."))
            }
        }
    }

    pub(super) fn font_weight(&mut self, spec: &FieldSpec, v: &Value, at: &At) -> R<bool> {
        let weight = FontWeight::from_json(v).map_err(|e| value_error(e, v, at))?;
        let n = f64::from(weight.get());
        let b = bounds(spec);
        if n < b.min || n > b.max {
            return Err(out_of_bounds(at, b.min, b.max, false));
        }
        Ok(true)
    }

    pub(super) fn view_box(&mut self, v: &Value, at: &At) -> R<ViewBox> {
        let items = v
            .as_array()
            .filter(|items| items.len() == 4)
            .ok_or_else(|| invalid(at, "A view box is a list of four numbers."))?;
        let mut n = [0.0; 4];
        for (i, ((x, side), slot)) in items
            .iter()
            .zip(self.c.value_types.view_box)
            .zip(n.iter_mut())
            .enumerate()
        {
            let b = Bounds::new(side[0], side[1]);
            *slot = number_from_json(x, b)
                .map_err(|e| field_error(e, x, &at.index(i), b))?
                .to_f64();
        }
        let [min_x, min_y, width, height] = n;
        ViewBox::new(min_x, min_y, width, height).map_err(|e| value_error(e, v, at))
    }

    pub(super) fn asset(&mut self, spec: &FieldSpec, v: &Value, at: &At) -> R<bool> {
        let id = text(v, at)?;
        AssetId::parse(id).map_err(|e| value_error(e, v, at))?;
        let facts = self
            .assets
            .get(id)
            .ok_or_else(|| invalid(at, "It names an asset the manifest does not list."))?;
        if let Some(kind) = &spec.asset_kind
            && kind_name(facts.kind) != kind
        {
            return Err(invalid(at, "It names an asset of another kind."));
        }
        if !spec.formats.is_empty() && !spec.formats.iter().any(|f| f == facts.format) {
            return Err(invalid(
                at,
                "This place does not take a file of that format.",
            ));
        }
        Ok(true)
    }

    pub(super) fn vector(&mut self, v: &Value, at: &At) -> R<bool> {
        let id = text(v, at)?;
        if self.drawings.contains(id) {
            Ok(true)
        } else {
            Err(invalid(
                at,
                "It names a drawing vectors.json does not hold.",
            ))
        }
    }

    pub(super) fn vector_color(&mut self, v: &Value, at: &At) -> R<bool> {
        let name = text(v, at)?;
        if name.contains(['{', '}']) {
            return Err(invalid(
                at,
                "A drawing color is a bare name, such as foreground, without braces.",
            ));
        }
        if name == "none" || name == "current" {
            return Ok(true);
        }
        if let Some(custom) = name.strip_prefix("custom.") {
            return self.custom_ref(custom, "color", at);
        }
        if self.c.token("color", name).is_some() {
            Ok(true)
        } else if let Some(canon) = token_alias(self.c, "color", name) {
            self.notes.retarget(at, name.to_owned(), canon.to_owned());
            Ok(true)
        } else if is_pack_name(name) {
            self.notes.unknown.push(at.text());
            Ok(false)
        } else {
            Err(invalid(at, "It is not the name of a color."))
        }
    }
}
