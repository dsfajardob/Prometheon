//! Asset templates: the check of a template file and the pure renderer that turns one into an
//! SVG file.
//!
//! A template is typed shapes ([`AssetTemplate`]), never SVG text. The renderer writes a closed
//! set of nine elements (`svg`, `g`, `rect`, `circle`, `ellipse`, `line`, `polygon`, `path`,
//! `text`) with a fixed list of attributes and escapes every value, so a made file holds no
//! script, link, style, entity, declaration or comment, and nothing here parses SVG.
//!
//! The check refuses what `validateAssetTemplates` in `scripts/sync-definitions.mjs` refuses.
//! Two of that script's rules need the file itself and belong to the loader: the id equals the
//! file name, and the secret scan.

use std::{collections::BTreeMap, fmt::Write as _};

use flow_contracts::{
    AssetTemplate, AssetTemplateSummary, PICTURE_SIDE_MAX_PX, PICTURE_SIDE_MIN_PX, Paint,
    PaletteColor, ShapeStyle, TEMPLATE_GROUP_DEPTH_MAX, TEMPLATE_PARAMS_MAX, TEMPLATE_SHAPES_MAX,
    TEMPLATE_TEXT_MAX_CHARS, TemplateParam, TemplateShape, TemplateText, TextAnchor, TextWeight,
};
use serde_json::Value;

/// A side of the drawing's own units.
const VIEW_SIDE_MAX: u32 = 4_096;
/// Every number of a shape is within plus or minus this.
const NUMBER_LIMIT: f64 = 100_000.0;
const PARAM_NAME_MAX: usize = 40;
const PATH_CHARACTERS: &str = "MmLlHhVvCcSsQqTtAaZz0123456789 .,+-eE";
const TEMPLATE_KEYS: &str =
    "schema_version id name description sort_index view_width view_height params shapes";
const STYLE_KEYS: &str = "fill stroke stroke_width opacity";

type Kinds<'a> = BTreeMap<&'a str, &'static str>;

/// Why a template file is refused or a template cannot be filled. The sentence is what the
/// agent or the person reads.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TemplateError {
    #[error("The template file cannot be read: {0}")]
    Unreadable(String),
    #[error("{0} has an unknown key '{1}'.")]
    UnknownKey(String, String),
    #[error("A template has schema_version 1, not {0}.")]
    SchemaVersion(u32),
    #[error("A template's id is a letter or digit, then letters, digits, '_' or '-'.")]
    BadId,
    #[error("A template's {0} must not be empty.")]
    Blank(&'static str),
    #[error("view_width and view_height must each be a whole number from 1 to 4096.")]
    ViewSide,
    #[error("A template has at most 24 params.")]
    TooManyParams,
    #[error("A template has at most 500 shapes.")]
    TooManyShapes,
    #[error("{0} is a fifth level of groups; a template has at most 4.")]
    GroupTooDeep(String),
    #[error("{0}: a param name is 1 to 40 of a-z, 0-9 and _.")]
    BadParamName(String),
    #[error("The param name '{0}' is used twice.")]
    RepeatedParam(String),
    #[error("{0} must be a colour #RGB, #RRGGBB or #RRGGBBAA.")]
    BadColour(String),
    #[error("{0}.max_chars must be 1 or more.")]
    BadMaxChars(String),
    #[error("'{0}' needs whole numbers 16 <= min <= default <= max <= 4096.")]
    BadSize(String),
    #[error("A template has at most one size param.")]
    TwoSizes,
    #[error("{0} names no {1} param called '{2}'.")]
    NoSuchParam(String, &'static str, String),
    #[error("{0} must be a finite number from -100000 to 100000.")]
    BadNumber(String),
    #[error("{0} holds only path letters, digits, spaces and . , + - e E.")]
    BadPath(String),
    #[error("{0} must be plain text of at most {1} characters.")]
    BadText(String, u32),
    #[error("Template '{0}' has no value called '{1}'.")]
    UnknownValue(String, String),
    #[error("'{0}' is needed and was not given.")]
    Needed(String),
    #[error("'{0}' must be a colour like #1A2B3C.")]
    NotAColour(String),
    #[error("'{0}' is longer than {1} characters.")]
    TooLong(String, u32),
    #[error("'{0}' must be a whole number between {1} and {2}.")]
    SizeOutOfRange(String, u32, u32),
    #[error("'{0}' holds a control character.")]
    ControlCharacter(String),
}

/// A filled template: the SVG text, its size in pixels and every value it was filled with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderedTemplate {
    pub svg: String,
    pub width_px: u32,
    pub height_px: u32,
    pub values: BTreeMap<String, String>,
}

/// Reads a template file: refuses a key that no type has (serde would drop it), then checks
/// the rules of [`validate_asset_template`].
pub fn parse_asset_template(raw_json: &str) -> Result<AssetTemplate, TemplateError> {
    let unreadable = |error: serde_json::Error| TemplateError::Unreadable(error.to_string());
    let raw: Value = serde_json::from_str(raw_json).map_err(unreadable)?;
    known_keys(&raw, "The template", Some(TEMPLATE_KEYS))?;
    for (i, param) in array(&raw, "params").iter().enumerate() {
        let keys = match param.get("kind").and_then(Value::as_str).unwrap_or("") {
            "color" => Some("kind name default"),
            "text" => Some("kind name default max_chars"),
            "size" => Some("kind name default min max"),
            _ => None,
        };
        known_keys(param, &format!("params[{i}]"), keys)?;
    }
    shape_keys_known(array(&raw, "shapes"), "shapes")?;
    let template: AssetTemplate = serde_json::from_value(raw).map_err(unreadable)?;
    validate_asset_template(&template)?;
    Ok(template)
}

pub fn validate_asset_template(template: &AssetTemplate) -> Result<(), TemplateError> {
    let id = template.id.as_str();
    let side = 1..=VIEW_SIDE_MAX;
    if template.schema_version != 1 {
        return Err(TemplateError::SchemaVersion(template.schema_version));
    }
    let id_char = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    let id_ok = id.starts_with(|c: char| c.is_ascii_alphanumeric()) && id.chars().all(id_char);
    ensure(id_ok, TemplateError::BadId)?;
    for (field, text) in [
        ("name", &template.name),
        ("description", &template.description),
    ] {
        if text.trim().is_empty() {
            return Err(TemplateError::Blank(field));
        }
    }
    if !side.contains(&template.view_width) || !side.contains(&template.view_height) {
        return Err(TemplateError::ViewSide);
    }
    if template.params.len() > TEMPLATE_PARAMS_MAX as usize {
        return Err(TemplateError::TooManyParams);
    }
    let mut kinds = Kinds::new();
    let mut sizes = 0_u32;
    for (i, param) in template.params.iter().enumerate() {
        let at = format!("params[{i}]");
        let (name, kind) = name_and_kind(param);
        let name_char = |b: u8| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_');
        let name_ok = (1..=PARAM_NAME_MAX).contains(&name.len()) && name.bytes().all(name_char);
        ensure(name_ok, TemplateError::BadParamName(at.clone()))?;
        if kinds.insert(name, kind).is_some() {
            return Err(TemplateError::RepeatedParam(name.to_owned()));
        }
        match param {
            TemplateParam::Color { default, .. } => colour(default, format!("{at}.default"))?,
            TemplateParam::Text { max_chars: 0, .. } => {
                return Err(TemplateError::BadMaxChars(at));
            }
            TemplateParam::Text {
                default: Some(text),
                max_chars,
                ..
            } => plain_text(text, *max_chars, format!("{at}.default"))?,
            TemplateParam::Text { default: None, .. } => {}
            TemplateParam::Size {
                default, min, max, ..
            } => {
                sizes += 1;
                let range = PICTURE_SIDE_MIN_PX..=PICTURE_SIDE_MAX_PX;
                if !range.contains(min) || !range.contains(max) || min > default || default > max {
                    return Err(TemplateError::BadSize(name.to_owned()));
                }
            }
        }
    }
    if sizes > 1 {
        return Err(TemplateError::TwoSizes);
    }
    check_shapes(&template.shapes, "shapes", 0, &kinds, &mut 0)
}

/// The template as it is listed: its size with every default, and no shapes.
#[must_use]
pub fn template_summary(template: &AssetTemplate) -> AssetTemplateSummary {
    let (width_px, height_px) = size_px(template, &BTreeMap::new());
    AssetTemplateSummary {
        id: template.id.clone(),
        name: template.name.clone(),
        description: template.description.clone(),
        params: template.params.clone(),
        width_px,
        height_px,
    }
}

/// Fills unset colour params of `template` from `palette` and returns the values to pass to
/// [`render_asset_template`].
///
/// Regular colour params take `palette` entries in declaration order; an explicit value in
/// `given` wins and still advances the positional slot. A colour param named `palette_<N>`
/// (1-based) takes entry `N` when unset and leaves the positional counter alone. Colour params
/// beyond the palette stay unset so [`render_asset_template`] uses their defaults; non-colour
/// params are untouched.
#[must_use]
pub fn bind_template_palette(
    template: &AssetTemplate,
    given: &BTreeMap<String, String>,
    palette: &[PaletteColor],
) -> BTreeMap<String, String> {
    let mut values = given.clone();
    if palette.is_empty() {
        return values;
    }
    let mut next = 0_usize;
    for param in &template.params {
        let name = match param {
            TemplateParam::Color { name, .. } => name,
            TemplateParam::Text { .. } | TemplateParam::Size { .. } => continue,
        };
        let slot = match palette_slot(name) {
            Some(index) => index,
            None => {
                let index = next;
                next += 1;
                index
            }
        };
        if !values.contains_key(name)
            && let Some(colour) = palette.get(slot)
        {
            values.insert(name.clone(), colour.hex.as_str().to_owned());
        }
    }
    values
}

/// 0-based index for a colour param named `palette_<N>` (1-based, positive digits, no leading
/// zero). Returns `Some(usize::MAX)` on overflow so it stays out of range without taking a
/// positional slot.
fn palette_slot(name: &str) -> Option<usize> {
    let digits = name.strip_prefix("palette_")?;
    let first = *digits.as_bytes().first()?;
    if !matches!(first, b'1'..=b'9') || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(digits.parse::<usize>().ok().map_or(usize::MAX, |n| n - 1))
}

/// Fills the template with the given values (defaults for the rest) and writes the SVG file.
/// The same input gives the same bytes.
pub fn render_asset_template(
    template: &AssetTemplate,
    given: &BTreeMap<String, String>,
) -> Result<RenderedTemplate, TemplateError> {
    validate_asset_template(template)?;
    let names: Vec<&str> = template.params.iter().map(|p| name_and_kind(p).0).collect();
    if let Some(name) = given.keys().find(|name| !names.contains(&name.as_str())) {
        let id = template.id.to_string();
        return Err(TemplateError::UnknownValue(id, name.clone()));
    }
    let mut values = BTreeMap::new();
    for param in &template.params {
        let name = name_and_kind(param).0.to_owned();
        let asked = given.get(&name);
        let value = match param {
            TemplateParam::Color { default, .. } => {
                let colour = asked.unwrap_or(default);
                if !is_colour(colour) {
                    return Err(TemplateError::NotAColour(name));
                }
                colour.clone()
            }
            TemplateParam::Text {
                default, max_chars, ..
            } => {
                let text = asked.or(default.as_ref());
                let text = text.ok_or_else(|| TemplateError::Needed(name.clone()))?;
                if text.chars().any(char::is_control) {
                    return Err(TemplateError::ControlCharacter(name));
                }
                if text.chars().count() > *max_chars as usize {
                    return Err(TemplateError::TooLong(name, *max_chars));
                }
                text.clone()
            }
            TemplateParam::Size {
                default, min, max, ..
            } => {
                let px = asked.map_or(Some(*default), |raw| {
                    raw.parse::<u32>()
                        .ok()
                        .filter(|px| (*min..=*max).contains(px))
                });
                let (min, max) = (*min, *max);
                let px = px.ok_or_else(|| TemplateError::SizeOutOfRange(name.clone(), min, max))?;
                px.to_string()
            }
        };
        values.insert(name, value);
    }
    let (width_px, height_px) = size_px(template, &values);
    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width_px}\" height=\"{height_px}\" \
         viewBox=\"0 0 {} {}\">",
        template.view_width, template.view_height
    );
    for shape in &template.shapes {
        write_shape(&mut svg, shape, &values);
    }
    svg.push_str("</svg>");
    Ok(RenderedTemplate {
        svg,
        width_px,
        height_px,
        values,
    })
}

fn name_and_kind(param: &TemplateParam) -> (&str, &'static str) {
    match param {
        TemplateParam::Color { name, .. } => (name, "colour"),
        TemplateParam::Text { name, .. } => (name, "text"),
        TemplateParam::Size { name, .. } => (name, "size"),
    }
}

/// The width the size param gives (its default when `values` lacks it), or the drawing's own;
/// the height follows the drawing's sides, rounded, at least 1.
fn size_px(template: &AssetTemplate, values: &BTreeMap<String, String>) -> (u32, u32) {
    let width = template.params.iter().find_map(|param| match param {
        TemplateParam::Size { name, default, .. } => Some(
            values
                .get(name)
                .and_then(|v| v.parse().ok())
                .unwrap_or(*default),
        ),
        TemplateParam::Color { .. } | TemplateParam::Text { .. } => None,
    });
    let width = width.unwrap_or(template.view_width);
    let view_width = u64::from(template.view_width.max(1));
    let height = (u64::from(width) * u64::from(template.view_height) + view_width / 2) / view_width;
    (width, u32::try_from(height.max(1)).unwrap_or(u32::MAX))
}

/// What a shape is drawn from: its element, its numbers (named as in the file) and its paint.
fn parts(shape: &TemplateShape) -> (&'static str, Vec<(&'static str, f64)>, Option<&ShapeStyle>) {
    match shape {
        TemplateShape::Rect {
            x,
            y,
            width: w,
            height: h,
            radius: rx,
            style,
        } => {
            let numbers = vec![
                ("x", *x),
                ("y", *y),
                ("width", *w),
                ("height", *h),
                ("radius", *rx),
            ];
            ("rect", numbers, Some(style))
        }
        TemplateShape::Circle { cx, cy, r, style } => (
            "circle",
            vec![("cx", *cx), ("cy", *cy), ("r", *r)],
            Some(style),
        ),
        TemplateShape::Ellipse {
            cx,
            cy,
            rx,
            ry,
            style,
        } => {
            let numbers = vec![("cx", *cx), ("cy", *cy), ("rx", *rx), ("ry", *ry)];
            ("ellipse", numbers, Some(style))
        }
        TemplateShape::Line {
            x1,
            y1,
            x2,
            y2,
            style,
        } => {
            let numbers = vec![("x1", *x1), ("y1", *y1), ("x2", *x2), ("y2", *y2)];
            ("line", numbers, Some(style))
        }
        TemplateShape::Polygon { style, .. } => ("polygon", Vec::new(), Some(style)),
        TemplateShape::Path { style, .. } => ("path", Vec::new(), Some(style)),
        TemplateShape::Text {
            x, y, size, style, ..
        } => (
            "text",
            vec![("x", *x), ("y", *y), ("size", *size)],
            Some(style),
        ),
        TemplateShape::Group { dx, dy, .. } => ("g", vec![("dx", *dx), ("dy", *dy)], None),
    }
}

fn check_shapes(
    shapes: &[TemplateShape],
    at: &str,
    depth: u32,
    kinds: &Kinds<'_>,
    count: &mut usize,
) -> Result<(), TemplateError> {
    for (i, shape) in shapes.iter().enumerate() {
        let at = format!("{at}[{i}]");
        *count += 1;
        if *count > TEMPLATE_SHAPES_MAX as usize {
            return Err(TemplateError::TooManyShapes);
        }
        let (_, numbers, style) = parts(shape);
        for (key, value) in numbers {
            finite(format!("{at}.{key}"), value)?;
        }
        if let Some(style) = style {
            for (key, paint) in [("fill", &style.fill), ("stroke", &style.stroke)] {
                let at = format!("{at}.style.{key}");
                match paint {
                    None | Some(Paint::None) => {}
                    Some(Paint::Hex(hex)) => colour(hex, at)?,
                    Some(Paint::Param(name)) => names_param(kinds, name, "colour", at)?,
                }
            }
            for (key, value) in [
                ("stroke_width", style.stroke_width),
                ("opacity", style.opacity),
            ] {
                if let Some(value) = value {
                    finite(format!("{at}.style.{key}"), value)?;
                }
            }
        }
        let text_at = format!("{at}.text");
        match shape {
            TemplateShape::Polygon { points, .. } => {
                for (j, [x, y]) in points.iter().enumerate() {
                    finite(format!("{at}.points[{j}].x"), *x)?;
                    finite(format!("{at}.points[{j}].y"), *y)?;
                }
            }
            TemplateShape::Path { d, .. } => {
                let path_ok = !d.is_empty() && d.chars().all(|c| PATH_CHARACTERS.contains(c));
                ensure(path_ok, TemplateError::BadPath(format!("{at}.d")))?;
            }
            TemplateShape::Text { text, .. } => match text {
                TemplateText::Literal(words) => {
                    plain_text(words, TEMPLATE_TEXT_MAX_CHARS, text_at)?
                }
                TemplateText::Param(name) => names_param(kinds, name, "text", text_at)?,
            },
            TemplateShape::Group { .. } if depth >= TEMPLATE_GROUP_DEPTH_MAX => {
                return Err(TemplateError::GroupTooDeep(at));
            }
            TemplateShape::Group { shapes, .. } => {
                check_shapes(shapes, &format!("{at}.shapes"), depth + 1, kinds, count)?;
            }
            TemplateShape::Rect { .. }
            | TemplateShape::Circle { .. }
            | TemplateShape::Ellipse { .. }
            | TemplateShape::Line { .. } => {}
        }
    }
    Ok(())
}

fn ensure(ok: bool, error: TemplateError) -> Result<(), TemplateError> {
    if ok { Ok(()) } else { Err(error) }
}

fn finite(at: String, number: f64) -> Result<(), TemplateError> {
    ensure(
        number.is_finite() && number.abs() <= NUMBER_LIMIT,
        TemplateError::BadNumber(at),
    )
}

fn names_param(
    kinds: &Kinds<'_>,
    name: &str,
    kind: &'static str,
    at: String,
) -> Result<(), TemplateError> {
    let error = TemplateError::NoSuchParam(at, kind, name.to_owned());
    ensure(kinds.get(name) == Some(&kind), error)
}

fn plain_text(text: &str, max: u32, at: String) -> Result<(), TemplateError> {
    let plain = !text.chars().any(char::is_control) && text.chars().count() <= max as usize;
    ensure(plain, TemplateError::BadText(at, max))
}

fn colour(raw: &str, at: String) -> Result<(), TemplateError> {
    ensure(is_colour(raw), TemplateError::BadColour(at))
}

/// `#` and 3, 6 or 8 hex digits.
fn is_colour(raw: &str) -> bool {
    raw.strip_prefix('#').is_some_and(|digits| {
        matches!(digits.len(), 3 | 6 | 8) && digits.bytes().all(|b| b.is_ascii_hexdigit())
    })
}

fn array<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value
        .get(key)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// `keys` is a space-separated list. A value that is not an object, or of an unknown kind, is
/// left to serde, which refuses it.
fn known_keys(value: &Value, at: &str, keys: Option<&str>) -> Result<(), TemplateError> {
    let (Some(object), Some(keys)) = (value.as_object(), keys) else {
        return Ok(());
    };
    match object
        .keys()
        .find(|key| !keys.split(' ').any(|k| k == key.as_str()))
    {
        Some(key) => Err(TemplateError::UnknownKey(at.to_owned(), key.clone())),
        None => Ok(()),
    }
}

fn shape_keys_known(shapes: &[Value], at: &str) -> Result<(), TemplateError> {
    for (i, shape) in shapes.iter().enumerate() {
        let at = format!("{at}[{i}]");
        let keys = match shape.get("shape").and_then(Value::as_str).unwrap_or("") {
            "rect" => Some("shape x y width height radius style"),
            "circle" => Some("shape cx cy r style"),
            "ellipse" => Some("shape cx cy rx ry style"),
            "line" => Some("shape x1 y1 x2 y2 style"),
            "polygon" => Some("shape points style"),
            "path" => Some("shape d style"),
            "text" => Some("shape x y size text anchor weight style"),
            "group" => Some("shape dx dy shapes"),
            _ => None,
        };
        known_keys(shape, &at, keys)?;
        if let Some(style) = shape.get("style") {
            known_keys(style, &format!("{at}.style"), Some(STYLE_KEYS))?;
        }
        shape_keys_known(array(shape, "shapes"), &format!("{at}.shapes"))?;
    }
    Ok(())
}

fn write_shape(out: &mut String, shape: &TemplateShape, values: &BTreeMap<String, String>) {
    let (element, numbers, style) = parts(shape);
    out.push('<');
    out.push_str(element);
    if let TemplateShape::Group { dx, dy, .. } = shape {
        let shift = format!("translate({} {})", number(*dx), number(*dy));
        attribute(out, "transform", &shift);
    } else {
        for (key, value) in numbers {
            let name = match key {
                "radius" => "rx",
                "size" => "font-size",
                other => other,
            };
            attribute(out, name, &number(value));
        }
    }
    if let Some(style) = style {
        for (attr, paint) in [("fill", &style.fill), ("stroke", &style.stroke)] {
            let colour = match paint {
                None => continue,
                Some(Paint::None) => "none",
                Some(Paint::Hex(hex)) => hex.as_str(),
                Some(Paint::Param(name)) => values.get(name).map_or("none", String::as_str),
            };
            attribute(out, attr, colour);
        }
        for (attr, value) in [
            ("stroke-width", style.stroke_width),
            ("opacity", style.opacity),
        ] {
            if let Some(value) = value {
                attribute(out, attr, &number(value));
            }
        }
    }
    match shape {
        TemplateShape::Polygon { points, .. } => {
            let points: Vec<String> = points
                .iter()
                .map(|[x, y]| format!("{},{}", number(*x), number(*y)))
                .collect();
            attribute(out, "points", &points.join(" "));
            out.push_str("/>");
        }
        TemplateShape::Path { d, .. } => {
            attribute(out, "d", d);
            out.push_str("/>");
        }
        TemplateShape::Text {
            text,
            anchor,
            weight,
            ..
        } => {
            attribute(out, "font-family", "sans-serif");
            let anchor = match anchor {
                TextAnchor::Start => "start",
                TextAnchor::Middle => "middle",
                TextAnchor::End => "end",
            };
            attribute(out, "text-anchor", anchor);
            let weight = match weight {
                TextWeight::Normal => "normal",
                TextWeight::Bold => "bold",
            };
            attribute(out, "font-weight", weight);
            out.push('>');
            let words = match text {
                TemplateText::Literal(words) => words.as_str(),
                TemplateText::Param(name) => values.get(name).map_or("", String::as_str),
            };
            escape_into(out, words);
            out.push_str("</text>");
        }
        TemplateShape::Group { shapes, .. } => {
            out.push('>');
            for shape in shapes {
                write_shape(out, shape, values);
            }
            out.push_str("</g>");
        }
        TemplateShape::Rect { .. }
        | TemplateShape::Circle { .. }
        | TemplateShape::Ellipse { .. }
        | TemplateShape::Line { .. } => out.push_str("/>"),
    }
}

fn attribute(out: &mut String, name: &str, value: &str) {
    let _ = write!(out, " {name}=\"");
    escape_into(out, value);
    out.push('"');
}

fn escape_into(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
}

/// At most three decimals, no exponent, no `-0`.
fn number(value: f64) -> String {
    let text = format!("{value:.3}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    (if text == "-0" { "0" } else { text }).to_owned()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::type_complexity)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    use serde_json::json;

    const SHIPPED: [&str; 5] = [
        include_str!("../../../definitions/asset-templates/icon.json"),
        include_str!("../../../definitions/asset-templates/button.json"),
        include_str!("../../../definitions/asset-templates/tile.json"),
        include_str!("../../../definitions/asset-templates/banner.json"),
        include_str!("../../../definitions/asset-templates/sprite_sheet.json"),
    ];
    const HOSTILE: &str = "</text><script>alert(1)</script>\" onload='alert(2)' &x;";

    /// A template that uses every shape; `label` has no default.
    fn every_shape() -> Value {
        json!({
            "schema_version": 1, "id": "every", "name": "Every", "description": "Each shape once.",
            "view_width": 100, "view_height": 50,
            "params": [
                { "kind": "color", "name": "bg", "default": "#102030" },
                { "kind": "color", "name": "ink", "default": "#fff" },
                { "kind": "text", "name": "label", "max_chars": 80 },
                { "kind": "size", "name": "width", "default": 200, "min": 16, "max": 1000 }
            ],
            "shapes": [
                { "shape": "rect", "x": 0, "y": 0, "width": 100, "height": 50, "radius": 4,
                  "style": { "fill": { "param": "bg" }, "stroke": "none", "opacity": 0.5 } },
                { "shape": "circle", "cx": 10, "cy": 10, "r": 1.23456, "style": { "fill": { "hex": "#ABCDEF80" } } },
                { "shape": "ellipse", "cx": 20, "cy": 20, "rx": 5, "ry": 3 },
                { "shape": "line", "x1": 0, "y1": 0, "x2": -0.0001, "y2": 50,
                  "style": { "stroke": { "param": "ink" }, "stroke_width": 2 } },
                { "shape": "polygon", "points": [[1, 2], [3, 4], [5, 0.5]] },
                { "shape": "path", "d": "M0 0 L10 10 C1.5e1,2 3,4 5 6 Z" },
                { "shape": "text", "x": 50, "y": 30, "size": 12, "text": { "param": "label" },
                  "anchor": "middle", "weight": "bold", "style": { "fill": { "param": "ink" } } },
                { "shape": "text", "x": 1, "y": 1, "size": 4, "text": { "literal": "a \"quoted\" & <b>" } },
                { "shape": "group", "dx": 5, "dy": -5, "shapes": [{ "shape": "circle", "cx": 1, "cy": 1, "r": 1 }] }
            ]
        })
    }

    fn parse(value: &Value) -> Result<AssetTemplate, TemplateError> {
        parse_asset_template(&value.to_string())
    }

    fn given(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    fn at(at: &str) -> String {
        at.to_owned()
    }

    #[test]
    fn validate_refuses_each_rule_of_the_script() {
        let nested = |levels: usize| {
            let mut shape = json!({ "shape": "circle", "cx": 1, "cy": 1, "r": 1 });
            for _ in 0..levels {
                shape = json!({ "shape": "group", "shapes": [shape] });
            }
            shape
        };
        let cases: Vec<(Box<dyn Fn(&mut Value)>, TemplateError)> = vec![
            (
                Box::new(|t| t["schema_version"] = json!(2)),
                TemplateError::SchemaVersion(2),
            ),
            (Box::new(|t| t["id"] = json!("-x")), TemplateError::BadId),
            (
                Box::new(|t| t["name"] = json!("  ")),
                TemplateError::Blank("name"),
            ),
            (
                Box::new(|t| t["view_width"] = json!(0)),
                TemplateError::ViewSide,
            ),
            (
                Box::new(|t| t["view_height"] = json!(4097)),
                TemplateError::ViewSide,
            ),
            (
                Box::new(|t| {
                    t["params"] = (0..25)
                        .map(|i| json!({ "kind": "color", "name": format!("c{i}"), "default": "#000" }))
                        .collect();
                }),
                TemplateError::TooManyParams,
            ),
            (
                Box::new(|t| {
                    t["shapes"] =
                        vec![json!({ "shape": "circle", "cx": 1, "cy": 1, "r": 1 }); 501].into()
                }),
                TemplateError::TooManyShapes,
            ),
            (
                Box::new(move |t| t["shapes"] = json!([nested(4), nested(5)])),
                TemplateError::GroupTooDeep(at(
                    "shapes[1].shapes[0].shapes[0].shapes[0].shapes[0]",
                )),
            ),
            (
                Box::new(|t| t["params"][0]["name"] = json!("Bg")),
                TemplateError::BadParamName(at("params[0]")),
            ),
            (
                Box::new(|t| t["params"][1]["name"] = json!("bg")),
                TemplateError::RepeatedParam(at("bg")),
            ),
            (
                Box::new(|t| t["params"][0]["default"] = json!("red")),
                TemplateError::BadColour(at("params[0].default")),
            ),
            (
                Box::new(|t| t["shapes"][1]["style"]["fill"] = json!({ "hex": "#12" })),
                TemplateError::BadColour(at("shapes[1].style.fill")),
            ),
            (
                Box::new(|t| t["params"][2]["max_chars"] = json!(0)),
                TemplateError::BadMaxChars(at("params[2]")),
            ),
            (
                Box::new(|t| {
                    t["params"][2]["max_chars"] = json!(3);
                    t["params"][2]["default"] = json!("four");
                }),
                TemplateError::BadText(at("params[2].default"), 3),
            ),
            (
                Box::new(|t| t["params"][3]["min"] = json!(15)),
                TemplateError::BadSize(at("width")),
            ),
            (
                Box::new(|t| t["params"][3]["max"] = json!(4097)),
                TemplateError::BadSize(at("width")),
            ),
            (
                Box::new(|t| t["params"][3]["default"] = json!(1001)),
                TemplateError::BadSize(at("width")),
            ),
            (
                Box::new(|t| {
                    t["params"][1] =
                        json!({ "kind": "size", "name": "h", "default": 20, "min": 16, "max": 40 })
                }),
                TemplateError::TwoSizes,
            ),
            (
                Box::new(|t| t["shapes"][0]["style"]["fill"] = json!({ "param": "nothing" })),
                TemplateError::NoSuchParam(at("shapes[0].style.fill"), "colour", at("nothing")),
            ),
            (
                Box::new(|t| t["shapes"][3]["style"]["stroke"] = json!({ "param": "label" })),
                TemplateError::NoSuchParam(at("shapes[3].style.stroke"), "colour", at("label")),
            ),
            (
                Box::new(|t| t["shapes"][6]["text"] = json!({ "param": "ink" })),
                TemplateError::NoSuchParam(at("shapes[6].text"), "text", at("ink")),
            ),
            (
                Box::new(|t| t["shapes"][2]["rx"] = json!(100_001)),
                TemplateError::BadNumber(at("shapes[2].rx")),
            ),
            (
                Box::new(|t| t["shapes"][4]["points"][2][1] = json!(-100_001)),
                TemplateError::BadNumber(at("shapes[4].points[2].y")),
            ),
            (
                Box::new(|t| t["shapes"][0]["style"]["opacity"] = json!(1e6)),
                TemplateError::BadNumber(at("shapes[0].style.opacity")),
            ),
            (
                Box::new(|t| t["shapes"][5]["d"] = json!("M0 0\"/><script>")),
                TemplateError::BadPath(at("shapes[5].d")),
            ),
            (
                Box::new(|t| t["shapes"][5]["d"] = json!("")),
                TemplateError::BadPath(at("shapes[5].d")),
            ),
            (
                Box::new(|t| t["shapes"][7]["text"] = json!({ "literal": "x".repeat(201) })),
                TemplateError::BadText(at("shapes[7].text"), 200),
            ),
            (
                Box::new(|t| t["shapes"][7]["text"] = json!({ "literal": "bell\u{7}" })),
                TemplateError::BadText(at("shapes[7].text"), 200),
            ),
            (
                Box::new(|t| t["script"] = json!("alert(1)")),
                TemplateError::UnknownKey(at("The template"), at("script")),
            ),
            (
                Box::new(|t| t["params"][0]["palette"] = json!(true)),
                TemplateError::UnknownKey(at("params[0]"), at("palette")),
            ),
            (
                Box::new(|t| t["shapes"][8]["shapes"][0]["href"] = json!("x.png")),
                TemplateError::UnknownKey(at("shapes[8].shapes[0]"), at("href")),
            ),
            (
                Box::new(|t| t["shapes"][0]["style"]["filter"] = json!("url(#f)")),
                TemplateError::UnknownKey(at("shapes[0].style"), at("filter")),
            ),
            (
                Box::new(|t| t["shapes"][8]["style"] = json!({})),
                TemplateError::UnknownKey(at("shapes[8]"), at("style")),
            ),
        ];
        parse(&every_shape()).expect("the base template is valid");
        for (spoil, expected) in cases {
            let mut template = every_shape();
            spoil(&mut template);
            assert_eq!(parse(&template).unwrap_err(), expected);
        }
        let mut unknown_shape = every_shape();
        unknown_shape["shapes"][0] = json!({ "shape": "image", "x": 0 });
        assert!(matches!(
            parse(&unknown_shape),
            Err(TemplateError::Unreadable(_))
        ));
        let mut infinite = parse(&every_shape()).unwrap();
        if let TemplateShape::Rect { x, .. } = &mut infinite.shapes[0] {
            *x = f64::NAN;
        }
        assert_eq!(
            validate_asset_template(&infinite),
            Err(TemplateError::BadNumber(at("shapes[0].x")))
        );
    }

    #[test]
    fn render_fills_defaults_and_refuses_bad_values_with_their_sentence() {
        let template = parse(&every_shape()).unwrap();
        let made = render_asset_template(&template, &given(&[("label", "Go")])).unwrap();
        assert_eq!(
            made.values,
            given(&[
                ("bg", "#102030"),
                ("ink", "#fff"),
                ("label", "Go"),
                ("width", "200")
            ])
        );
        let long = "x".repeat(81);
        let cases = [
            (
                vec![("label", "Go"), ("nope", "1")],
                "Template 'every' has no value called 'nope'.",
            ),
            (vec![], "'label' is needed and was not given."),
            (
                vec![("label", "Go"), ("bg", "red")],
                "'bg' must be a colour like #1A2B3C.",
            ),
            (
                vec![("label", "Go"), ("ink", "#fff\" onload=\"x")],
                "'ink' must be a colour like #1A2B3C.",
            ),
            (
                vec![("label", long.as_str())],
                "'label' is longer than 80 characters.",
            ),
            (
                vec![("label", "a\nb")],
                "'label' holds a control character.",
            ),
            (
                vec![("label", "Go"), ("width", "15")],
                "'width' must be a whole number between 16 and 1000.",
            ),
            (
                vec![("label", "Go"), ("width", "1001")],
                "'width' must be a whole number between 16 and 1000.",
            ),
            (
                vec![("label", "Go"), ("width", "1e2")],
                "'width' must be a whole number between 16 and 1000.",
            ),
        ];
        for (values, sentence) in cases {
            let error = render_asset_template(&template, &given(&values)).unwrap_err();
            assert_eq!(error.to_string(), sentence);
        }
    }

    /// Every element name and every attribute name in the output's tags.
    fn scan(svg: &str) -> (BTreeSet<String>, BTreeSet<String>) {
        let (mut elements, mut attributes) = (BTreeSet::new(), BTreeSet::new());
        let mut rest = svg;
        while let Some(open) = rest.find('<') {
            let close = open + rest[open..].find('>').unwrap();
            let tag = rest[open + 1..close]
                .trim_start_matches('/')
                .trim_end_matches('/');
            let (name, mut attrs) = tag.split_once(' ').unwrap_or((tag, ""));
            elements.insert(name.to_owned());
            while let Some(eq) = attrs.find("=\"") {
                attributes.insert(attrs[..eq].trim().to_owned());
                let end = eq + 2 + attrs[eq + 2..].find('"').unwrap();
                attrs = &attrs[end + 1..];
            }
            assert_eq!(attrs.trim(), "", "stray text in <{tag}>");
            rest = &rest[close + 1..];
        }
        (elements, attributes)
    }

    fn assert_inert(svg: &str) {
        for banned in ["<!", "<?", "-->", "style", "href", "url("] {
            assert!(!svg.contains(banned), "{banned} in {svg}");
        }
        for (i, _) in svg.match_indices('&') {
            let tail = &svg[i..];
            assert!(
                ["&amp;", "&lt;", "&gt;", "&quot;", "&apos;"]
                    .iter()
                    .any(|e| tail.starts_with(e)),
                "an entity at {i} in {svg}"
            );
        }
    }

    #[test]
    fn output_has_only_the_nine_elements_and_the_fixed_attributes() {
        let template = parse(&every_shape()).unwrap();
        let svg = render_asset_template(&template, &given(&[("label", HOSTILE)]))
            .unwrap()
            .svg;
        let (elements, attributes) = scan(&svg);
        let nine = [
            "svg", "g", "rect", "circle", "ellipse", "line", "polygon", "path", "text",
        ];
        assert_eq!(elements, nine.iter().map(|e| (*e).to_owned()).collect());
        let allowed = [
            "xmlns",
            "width",
            "height",
            "viewBox",
            "x",
            "y",
            "rx",
            "cx",
            "cy",
            "r",
            "ry",
            "x1",
            "y1",
            "x2",
            "y2",
            "points",
            "d",
            "font-size",
            "font-family",
            "text-anchor",
            "font-weight",
            "transform",
            "fill",
            "stroke",
            "stroke-width",
            "opacity",
        ];
        assert!(
            attributes.iter().all(|a| allowed.contains(&a.as_str())),
            "{attributes:?}"
        );
        assert!(svg.contains(
            "&lt;/text&gt;&lt;script&gt;alert(1)&lt;/script&gt;&quot; onload=&apos;alert(2)&apos; &amp;x;"
        ));
        assert!(svg.contains("a &quot;quoted&quot; &amp; &lt;b&gt;"));
        assert!(svg.contains(" font-family=\"sans-serif\""));
        assert!(svg.contains("<g transform=\"translate(5 -5)\">"));
        assert_inert(&svg);
    }

    #[test]
    fn size_sets_the_width_and_numbers_are_short_and_stable() {
        let template = parse(&every_shape()).unwrap();
        let values = given(&[("label", "Go"), ("width", "400")]);
        let made = render_asset_template(&template, &values).unwrap();
        assert_eq!((made.width_px, made.height_px), (400, 200));
        assert!(made.svg.starts_with(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"400\" height=\"200\" viewBox=\"0 0 100 50\">"
        ));
        assert!(made.svg.contains("r=\"1.235\""));
        assert!(made.svg.contains("x2=\"0\" y2=\"50\""));
        assert!(made.svg.contains("points=\"1,2 3,4 5,0.5\""));
        assert_eq!(made, render_asset_template(&template, &values).unwrap());
    }

    #[test]
    fn summary_gives_the_default_size() {
        let summary = template_summary(&parse(&every_shape()).unwrap());
        assert_eq!((summary.width_px, summary.height_px), (200, 100));
        let mut no_size = every_shape();
        no_size["params"].as_array_mut().unwrap().pop();
        let summary = template_summary(&parse(&no_size).unwrap());
        assert_eq!((summary.width_px, summary.height_px), (100, 50));
    }

    #[test]
    fn every_shipped_template_validates_and_renders_with_its_defaults() {
        for raw in SHIPPED {
            let template = parse_asset_template(raw).unwrap();
            let summary = template_summary(&template);
            let made = render_asset_template(&template, &BTreeMap::new()).unwrap();
            assert_eq!(
                (made.width_px, made.height_px),
                (summary.width_px, summary.height_px)
            );
            assert_eq!(summary.params, template.params);
            assert_inert(&made.svg);
        }
        let banner = template_summary(&parse_asset_template(SHIPPED[3]).unwrap());
        assert_eq!((banner.width_px, banner.height_px), (1200, 300));
    }

    fn palette(hexes: &[&str]) -> Vec<PaletteColor> {
        hexes
            .iter()
            .map(|hex| PaletteColor {
                hex: flow_contracts::HexColor::new(hex).unwrap(),
                name: None,
            })
            .collect()
    }

    fn template_with_params(params: Value) -> AssetTemplate {
        parse(&json!({
            "schema_version": 1, "id": "palette_test", "name": "Palette test",
            "description": "Tests palette binding.", "view_width": 64, "view_height": 64,
            "params": params,
            "shapes": [{ "shape": "circle", "cx": 32, "cy": 32, "r": 16 }]
        }))
        .unwrap()
    }

    #[test]
    fn bind_template_palette_fills_declaration_order_advances_past_given_and_keeps_defaults() {
        let template = template_with_params(json!([
            { "kind": "color", "name": "bg", "default": "#101010" },
            { "kind": "text", "name": "palette_1", "default": "Title", "max_chars": 20 },
            { "kind": "color", "name": "accent", "default": "#202020" },
            { "kind": "size", "name": "width", "default": 128, "min": 16, "max": 512 },
            { "kind": "color", "name": "ink", "default": "#303030" }
        ]));
        let three = ["#aa1111", "#bb2222", "#cc3333"];
        let cases: [(&str, &[(&str, &str)], &[&str], &[(&str, &str)], [&str; 5]); 5] = [
            (
                "fills unset colours in declaration order; non-colours untouched",
                &[("palette_1", "Hi"), ("width", "256")],
                &three,
                &[
                    ("bg", "#AA1111"),
                    ("accent", "#BB2222"),
                    ("ink", "#CC3333"),
                    ("palette_1", "Hi"),
                    ("width", "256"),
                ],
                ["#AA1111", "#BB2222", "#CC3333", "Hi", "256"],
            ),
            (
                "explicit first colour wins and advances positional slot",
                &[("bg", "#ABCDEF")],
                &three,
                &[("bg", "#ABCDEF"), ("accent", "#BB2222"), ("ink", "#CC3333")],
                ["#ABCDEF", "#BB2222", "#CC3333", "Title", "128"],
            ),
            (
                "explicit middle colour wins and advances positional slot",
                &[("accent", "#fedcba")],
                &three,
                &[("bg", "#AA1111"), ("accent", "#fedcba"), ("ink", "#CC3333")],
                ["#AA1111", "#fedcba", "#CC3333", "Title", "128"],
            ),
            (
                "short palette leaves remaining colours unset for defaults",
                &[],
                &["#aa1111"],
                &[("bg", "#AA1111")],
                ["#AA1111", "#202020", "#303030", "Title", "128"],
            ),
            (
                "empty palette leaves all colours unset for defaults",
                &[("palette_1", "Keep")],
                &[],
                &[("palette_1", "Keep")],
                ["#101010", "#202020", "#303030", "Keep", "128"],
            ),
        ];
        for (case, input, hexes, expected_bound, [bg, accent, ink, label, width]) in cases {
            let bound = bind_template_palette(&template, &given(input), &palette(hexes));
            assert_eq!(bound, given(expected_bound), "{case}");
            let rendered = render_asset_template(&template, &bound).unwrap();
            let expected = given(&[
                ("bg", bg),
                ("accent", accent),
                ("ink", ink),
                ("palette_1", label),
                ("width", width),
            ]);
            assert_eq!(rendered.values, expected, "{case}");
        }
    }

    #[test]
    fn bind_template_palette_handles_one_based_named_slots_without_moving_positional_counter() {
        let template = template_with_params(json!([
            { "kind": "color", "name": "palette_3", "default": "#030303" },
            { "kind": "color", "name": "bg", "default": "#101010" },
            { "kind": "color", "name": "palette_1", "default": "#010101" },
            { "kind": "color", "name": "palette_9", "default": "#090909" },
            { "kind": "color", "name": "palette_999999999999999999999999", "default": "#999999" },
            { "kind": "color", "name": "accent", "default": "#202020" },
            { "kind": "color", "name": "palette_0", "default": "#000000" }
        ]));
        let colours = palette(&["#111111", "#222222", "#333333"]);
        let bound = bind_template_palette(&template, &BTreeMap::new(), &colours);
        assert_eq!(
            bound,
            given(&[
                ("palette_3", "#333333"),
                ("bg", "#111111"),
                ("palette_1", "#111111"),
                ("accent", "#222222"),
                ("palette_0", "#333333"),
            ])
        );
        let rendered = render_asset_template(&template, &bound).unwrap();
        assert_eq!(rendered.values["palette_9"], "#090909");
        assert_eq!(
            rendered.values["palette_999999999999999999999999"],
            "#999999"
        );

        let explicit = bind_template_palette(
            &template,
            &given(&[("palette_3", "#ABCDEF"), ("palette_1", "#FEDCBA")]),
            &colours,
        );
        assert_eq!(
            explicit,
            given(&[
                ("palette_3", "#ABCDEF"),
                ("bg", "#111111"),
                ("palette_1", "#FEDCBA"),
                ("accent", "#222222"),
                ("palette_0", "#333333"),
            ])
        );
    }
}
