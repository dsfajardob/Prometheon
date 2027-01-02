//! Art, sprites, annotations and sounds.

use flow_contracts::ThemePackTouch;
use serde_json::{Map, Value};

use super::walk::{ArtForm, ArtOutcome, Walk};
use super::{At, R, invalid, is_pack_name, number_at, object, out_of_bounds, text};

impl Walk<'_> {
    /// What fills each art slot (`art: { <art slot>: art }`, `assets.art`).
    pub(super) fn art(&mut self, art: &Map<String, Value>, at: &At) -> R<()> {
        let c = self.c;
        for (i, (name, v)) in art.iter().enumerate() {
            let here = at.key(name, i);
            let Some(slot) = c.assets.image_slots.get(name) else {
                self.notes.unknown(&here);
                continue;
            };
            let Some(kept) = self.art_slot(name, &slot.takes, object(v, &here)?, &here)? else {
                continue;
            };
            if slot.guarded && !c.guarded.art.contains(name) {
                // A guarded surface keeps the built-in art: checked, then left out.
                self.notes.ignore(&here);
                continue;
            }
            self.applied(kept, ThemePackTouch::Images, &here);
        }
        Ok(())
    }

    /// What fills one art slot. Exactly one key of the contract's forms says its form, and the
    /// slot takes that form; an art that breaks this meets the contract's outcome for it
    /// (`assets.art.outcomes`): refused, or left out and reported (`None`).
    fn art_slot(
        &mut self,
        name: &str,
        takes: &[String],
        map: &Map<String, Value>,
        here: &At,
    ) -> R<Option<bool>> {
        let c = self.c;
        let extra = self.extra;
        let outcomes = &extra.art_outcomes;
        let present: Vec<&ArtForm> = extra
            .art
            .iter()
            .filter(|form| map.contains_key(&form.key))
            .collect();
        let (form, outcome) = match present.as_slice() {
            [form] if takes.contains(&form.name) => (Some(*form), None),
            [_] => (None, Some(outcomes.form_not_taken)),
            [] => (None, Some(outcomes.no_form)),
            _ => (None, Some(outcomes.two_forms)),
        };
        let Some(form) = form else {
            match outcome {
                Some(ArtOutcome::Refused) | None => {
                    return Err(invalid(
                        here,
                        "Art holds exactly one key of its forms (image, vector or sprite), of a form this slot takes.",
                    ));
                }
                Some(ArtOutcome::Unknown) => self.notes.unknown(here),
                Some(ArtOutcome::Ignored) => self.notes.ignore(here),
            }
            return Ok(None);
        };
        let fields = match &form.backdrop {
            Some(backdrop) if c.assets.backdrop_surfaces.contains_key(name) => backdrop,
            Some(_) | None => &form.fields,
        };
        // A field that names a sprite is checked here; the others by the walk of fields.
        let mut rest = map.clone();
        for key in &form.sprites {
            let Some(x) = rest.remove(key) else { continue };
            let at_k = here.field(key);
            if !self.sprites.contains(text(&x, &at_k)?) {
                return Err(invalid(
                    &at_k,
                    "It names a sprite theme.json does not give.",
                ));
            }
        }
        self.fields(fields, &[], &rest, here).map(Some)
    }

    pub(super) fn sprites(&mut self, sprites: &Map<String, Value>, at: &At) -> R<()> {
        let c = self.c;
        for (i, (id, v)) in sprites.iter().enumerate() {
            let here = at.key(id, i);
            if !is_pack_name(id) {
                return Err(invalid(
                    &here,
                    "A sprite's id is a pack name: a lowercase letter, then lowercase letters, digits, - or _.",
                ));
            }
            let map = object(v, &here)?;
            if !self.fields(&c.assets.sprite, &[], map, &here)? {
                self.notes.drop(&here);
                continue;
            }
            // Read as the field check read them, so a number written as text meets the rule.
            let number = |key: &str| -> R<Option<f64>> {
                let given = map.get(key).or_else(|| {
                    c.assets
                        .sprite
                        .get(key)
                        .and_then(|spec| spec.default.as_ref())
                });
                given.map(|v| number_at(v, &here.field(key))).transpose()
            };
            if let (Some(fps), Some(frames)) = (number("fps")?, number("frames")?) {
                let most = c.assets.sprite_max_loops_per_second as f64 * frames;
                if fps > most {
                    let least = c
                        .assets
                        .sprite
                        .get("fps")
                        .and_then(|f| f.min)
                        .unwrap_or(1.0);
                    return Err(out_of_bounds(&here.field("fps"), least, most, false));
                }
            }
        }
        Ok(())
    }

    pub(super) fn annotations(&mut self, annotations: &Map<String, Value>, at: &At) -> R<()> {
        let c = self.c;
        for (i, (key, v)) in annotations.iter().enumerate() {
            let here = at.key(key, i);
            if key != "anchors" {
                self.notes.unknown(&here);
                continue;
            }
            let anchors = v
                .as_array()
                .ok_or_else(|| invalid(&here, "It is a list of anchor names."))?;
            let mut shown = 0;
            for (j, anchor) in anchors.iter().enumerate() {
                let at_a = here.index(j);
                match c.annotations.get(text(anchor, &at_a)?) {
                    Some(a) if a.guarded && !c.guarded.anchors.contains(text(anchor, &at_a)?) => {
                        self.notes.ignore(&at_a);
                    }
                    Some(_) => {
                        shown += 1;
                        self.notes.apply(ThemePackTouch::Layout);
                    }
                    None => self.notes.unknown(&at_a),
                }
            }
            if shown == 0 {
                // A list that shows none of this core's margin notes still decides which
                // show: none (`annotations.select`), so it applies as one entry.
                self.notes.apply(ThemePackTouch::Layout);
            }
        }
        Ok(())
    }

    pub(super) fn sounds(&mut self, sounds: &Map<String, Value>, at: &At) -> R<()> {
        let c = self.c;
        let extra = self.extra;
        for (i, (slot, v)) in sounds.iter().enumerate() {
            let here = at.key(slot, i);
            if !c.assets.sound_slots.contains(slot) {
                self.notes.unknown(&here);
                continue;
            }
            let Some(spec) = &extra.sound else {
                self.notes.unknown(&here);
                continue;
            };
            let kept = self.value(spec, v, &here)?;
            self.applied(kept, ThemePackTouch::Sounds, &here);
        }
        Ok(())
    }
}
