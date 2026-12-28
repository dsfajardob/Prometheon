//! Art, sprites, annotations and sounds.

use flow_contracts::ThemePackTouch;
use serde_json::{Map, Value};

use super::walk::Walk;
use super::{At, R, invalid, is_pack_name, number_at, object, out_of_bounds, text};

impl Walk<'_> {
    /// What fills each art slot. The contract names the slots and what each takes but not the
    /// section's JSON (a gap reported to the orchestrator); this reads `art: { <slot>: { image,
    /// ...picture fields } | { vector } | { sprite } }`, the backdrop fields on a backdrop.
    pub(super) fn art(&mut self, art: &Map<String, Value>, at: &At) -> R<()> {
        let c = self.c;
        for (i, (name, v)) in art.iter().enumerate() {
            let here = at.key(name, i);
            let Some(slot) = c.assets.image_slots.get(name) else {
                self.notes.unknown(&here);
                continue;
            };
            let kept = self.art_slot(name, &slot.takes, object(v, &here)?, &here)?;
            if slot.guarded && !c.guarded.art.contains(name) {
                // A guarded surface keeps the built-in art: checked, then left out.
                self.notes.ignore(&here);
                continue;
            }
            self.applied(kept, ThemePackTouch::Images, &here);
        }
        Ok(())
    }

    /// What fills one art slot, against what the slot takes.
    fn art_slot(
        &mut self,
        name: &str,
        takes: &[String],
        map: &Map<String, Value>,
        here: &At,
    ) -> R<bool> {
        let c = self.c;
        let extra = self.extra;
        let forms: Vec<&str> = [
            ("image", "picture"),
            ("vector", "vector"),
            ("sprite", "sprite"),
        ]
        .into_iter()
        .filter(|(key, _)| map.contains_key(*key))
        .map(|(_, form)| form)
        .collect();
        let [form] = forms.as_slice() else {
            return Err(invalid(
                here,
                "Art is exactly one of a picture (image), a drawing (vector) or a sprite (sprite).",
            ));
        };
        if !takes.iter().any(|t| t.as_str() == *form) {
            return Err(invalid(
                here,
                "This art slot does not take this kind of art.",
            ));
        }
        match *form {
            "picture" if c.assets.backdrop_surfaces.contains_key(name) => {
                self.fields(&extra.backdrop, &[], map, here)
            }
            "picture" => self.fields(&extra.picture, &[], map, here),
            "vector" => self.fields(&extra.art_vector, &[], map, here),
            _ => {
                for (j, (key, x)) in map.iter().enumerate() {
                    let at_k = here.key(key, j);
                    if key != "sprite" {
                        self.notes.unknown(&at_k);
                    } else if !self.sprites.contains(text(x, &at_k)?) {
                        return Err(invalid(
                            &at_k,
                            "It names a sprite theme.json does not give.",
                        ));
                    }
                }
                Ok(true)
            }
        }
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
            for (j, anchor) in anchors.iter().enumerate() {
                let at_a = here.index(j);
                match c.annotations.get(text(anchor, &at_a)?) {
                    Some(a) if a.guarded && !c.guarded.anchors.contains(text(anchor, &at_a)?) => {
                        self.notes.ignore(&at_a);
                    }
                    Some(_) => self.notes.apply(ThemePackTouch::Layout),
                    None => self.notes.unknown(&at_a),
                }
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
            let kept = self.value(&extra.sound, v, &here)?;
            self.applied(kept, ThemePackTouch::Sounds, &here);
        }
        Ok(())
    }
}
