//! icons.json and vectors.json.

use flow_contracts::{ThemePackTouch, ThemeSizeUnit};
use serde_json::{Map, Value};

use crate::theme_values::{PathData, ViewBox};

use super::walk::Walk;
use super::{
    At, R, invalid, is_pack_name, items_out_of_bounds, number_at, number_of, object, text,
    too_large, value_error,
};

impl Walk<'_> {
    pub(super) fn icons(&mut self, icons: &Map<String, Value>, file: &str) -> R<()> {
        let c = self.c;
        let root = At::root(file);
        let default_grid = c
            .icons
            .set
            .get("grid")
            .and_then(|g| g.default.as_ref())
            .and_then(number_of)
            .unwrap_or(24.0);
        for (i, (key, v)) in icons.iter().enumerate() {
            let here = root.key(key, i);
            if key != "sets" {
                self.notes.unknown(&here);
                continue;
            }
            for (j, (context, set)) in object(v, &here)?.iter().enumerate() {
                let at_c = here.key(context, j);
                if !c.icons.contexts.contains(context) {
                    self.notes.unknown(&at_c);
                    continue;
                }
                let set = object(set, &at_c)?;
                let mut fields = set.clone();
                let drawn = fields.remove("icons");
                self.fields(&c.icons.set, &[], &fields, &at_c)?;
                // Read as the field check read it, so a grid written as text is the grid.
                let grid = match set.get("grid") {
                    Some(g) => number_at(g, &at_c.field("grid"))?,
                    None => default_grid,
                };
                let view = ViewBox::new(0.0, 0.0, grid, grid)
                    .map_err(|e| value_error(e, &Value::Null, &at_c.field("grid")))?;
                let Some(drawn) = drawn else { continue };
                let at_d = at_c.field("icons");
                for (k, (name, paths)) in object(&drawn, &at_d)?.iter().enumerate() {
                    let at_n = at_d.key(name, k);
                    if !c.icons.names.contains(name) {
                        match c
                            .aliases
                            .icons
                            .get(name)
                            .filter(|a| c.icons.names.contains(*a))
                        {
                            Some(canon) => self.notes.alias(&at_n, canon),
                            None => {
                                self.notes.unknown(&at_n);
                                continue;
                            }
                        }
                    }
                    let list = paths
                        .as_array()
                        .ok_or_else(|| invalid(&at_n, "An icon is a list of path data."))?;
                    if list.is_empty() || list.len() > c.icons.max_paths {
                        return Err(items_out_of_bounds(&at_n, 1, c.icons.max_paths));
                    }
                    for (p, path) in list.iter().enumerate() {
                        let at_p = at_n.index(p);
                        PathData::parse(text(path, &at_p)?, view)
                            .map_err(|e| value_error(e, path, &at_p))?;
                    }
                    self.notes.apply(ThemePackTouch::Icons);
                }
            }
        }
        Ok(())
    }

    pub(super) fn vectors(&mut self, vectors: &Map<String, Value>, file: &str) -> R<()> {
        let c = self.c;
        let root = At::root(file);
        for (i, (key, v)) in vectors.iter().enumerate() {
            let here = root.key(key, i);
            if key != "drawings" {
                self.notes.unknown(&here);
                continue;
            }
            let drawings = object(v, &here)?;
            if drawings.len() > c.assets.max_drawings {
                return Err(too_large(
                    here.text(),
                    drawings.len() as u64,
                    c.assets.max_drawings as u64,
                    ThemeSizeUnit::Entries,
                ));
            }
            for (j, (id, drawing)) in drawings.iter().enumerate() {
                let at_d = here.key(id, j);
                if !is_pack_name(id) {
                    return Err(invalid(
                        &at_d,
                        "A drawing's id is a pack name: a lowercase letter, then lowercase letters, digits, - or _.",
                    ));
                }
                self.drawing(object(drawing, &at_d)?, &at_d)?;
                self.drawings.insert(id.clone());
            }
        }
        Ok(())
    }

    pub(super) fn drawing(&mut self, drawing: &Map<String, Value>, at: &At) -> R<()> {
        let c = self.c;
        let box_at = at.field("view_box");
        let view = drawing
            .get("view_box")
            .ok_or_else(|| invalid(&box_at, "It is missing."))?;
        self.view = Some(self.view_box(view, &box_at)?);
        let paths_at = at.field("paths");
        let paths = drawing
            .get("paths")
            .ok_or_else(|| invalid(&paths_at, "It is missing."))?;
        for (i, key) in drawing.keys().enumerate() {
            if key != "view_box" && key != "paths" {
                self.notes.unknown(&at.key(key, i));
            }
        }
        if let Some(spec) = c.assets.drawing.get("paths") {
            self.value(spec, paths, &paths_at)?;
        }
        for (i, path) in paths.as_array().into_iter().flatten().enumerate() {
            let at_p = paths_at.index(i);
            self.fields(&c.assets.drawing_path, &[], object(path, &at_p)?, &at_p)?;
        }
        self.view = None;
        Ok(())
    }
}
