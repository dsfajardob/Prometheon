//! The graph and the terminal.

use flow_contracts::ThemePackTouch;
use serde_json::{Map, Value};

use super::walk::Walk;
use super::{At, R, invalid, object, text};

impl Walk<'_> {
    pub(super) fn graph(&mut self, graph: &Map<String, Value>, at: &At) -> R<()> {
        let c = self.c;
        let extra = self.extra;
        for (i, (key, v)) in graph.iter().enumerate() {
            let here = at.key(key, i);
            match key.as_str() {
                "background" => {
                    let kept = self.fields(&c.graph.background, &[], object(v, &here)?, &here)?;
                    self.applied(kept, ThemePackTouch::Graph, &here);
                }
                "ports" => {
                    let kept = self.fields(&c.graph.port, &[], object(v, &here)?, &here)?;
                    self.applied(kept, ThemePackTouch::Graph, &here);
                }
                "edges" => {
                    for (j, (kind, entry)) in object(v, &here)?.iter().enumerate() {
                        let at_k = here.key(kind, j);
                        if *kind == c.graph.edge_all || c.graph.edge_kinds.contains(kind) {
                            self.edge(object(entry, &at_k)?, &at_k)?;
                        } else {
                            self.notes.unknown(&at_k);
                        }
                    }
                }
                "charts" => {
                    for (j, (field, x)) in object(v, &here)?.iter().enumerate() {
                        let at_f = here.key(field, j);
                        let kept = match field.as_str() {
                            "series" => self.value(&c.graph.chart_series, x, &at_f)?,
                            "fills" => self.value(&extra.fills, x, &at_f)?,
                            _ => {
                                self.notes.unknown.push(at_f.text());
                                false
                            }
                        };
                        self.applied(kept, ThemePackTouch::Graph, &at_f);
                    }
                }
                _ => self.notes.unknown(&here),
            }
        }
        Ok(())
    }

    pub(super) fn applied(&mut self, kept: bool, touch: ThemePackTouch, at: &At) {
        if kept {
            self.notes.apply(touch);
        } else {
            self.notes.drop(at);
        }
    }

    pub(super) fn edge(&mut self, entry: &Map<String, Value>, at: &At) -> R<()> {
        let c = self.c;
        for (i, (key, v)) in entry.iter().enumerate() {
            let here = at.key(key, i);
            let kept = if key == "path" {
                self.edge_path(v, &here)?
            } else if let Some(spec) = c.graph.paint.get(key) {
                self.value(spec, v, &here)?
            } else if c.graph.edge_states.contains(key) {
                self.fields(&c.graph.paint, &[], object(v, &here)?, &here)?
            } else {
                self.notes.unknown.push(here.text());
                false
            };
            self.applied(kept, ThemePackTouch::Graph, &here);
        }
        Ok(())
    }

    pub(super) fn edge_path(&mut self, v: &Value, at: &At) -> R<bool> {
        let forms = &self.c.graph.path_forms;
        match v {
            Value::String(form) => match forms.get(form) {
                Some(fields) if fields.values().any(|f| f.required) => Err(invalid(
                    at,
                    "This path form needs fields of its own: write it as { kind, ... }.",
                )),
                Some(_) => Ok(true),
                None => Err(invalid(at, "It names no path form of the contract.")),
            },
            Value::Object(map) => {
                let kind_at = at.field("kind");
                let form = map
                    .get("kind")
                    .ok_or_else(|| invalid(&kind_at, "It is missing."))?;
                let fields = forms
                    .get(text(form, &kind_at)?)
                    .ok_or_else(|| invalid(&kind_at, "It names no path form of the contract."))?;
                let mut rest = map.clone();
                rest.remove("kind");
                self.fields(fields, &[], &rest, at)
            }
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => Err(invalid(
                at,
                "A path is the name of a form, or { kind, ... }.",
            )),
        }
    }

    pub(super) fn terminal(&mut self, terminal: &Map<String, Value>, at: &At) -> R<()> {
        let c = self.c;
        for (i, (key, v)) in terminal.iter().enumerate() {
            let here = at.key(key, i);
            let kept = if key == "font" {
                self.font_fallbacks =
                    Some(c.terminal.font_fallbacks.as_slice()).filter(|f| !f.is_empty());
                let read = self.font(v, &here);
                self.font_fallbacks = None;
                read.map(|()| true)?
            } else if let Some(spec) = c.terminal.fields.get(key) {
                self.value(spec, v, &here)?
            } else {
                self.notes.unknown.push(here.text());
                false
            };
            self.applied(kept, ThemePackTouch::Terminal, &here);
        }
        Ok(())
    }
}
