//! Pure parsers for the values of a theme (EPC-025; spec §4.2 and §6.3; build plan §B.2 to §B.5).
//!
//! This is the safety boundary for theme data. Every parser reads text or JSON into a typed
//! value, or refuses it with a [`ValueError`] that holds none of the input. Every value is
//! written back from its typed fields only: `Display` (or `to_json`) gives the theme form, which
//! parses back to the same value, and `to_css` gives the text the compiler puts in a stylesheet.
//! The only names of the author's that reach CSS are checked ones: a font family (letters,
//! digits, spaces and hyphens, always quoted) and an asset id (as `--asset-<id>`, spec §4.6).
//! A token reference is written as the CSS variable the caller resolves from the contract.

use std::fmt::{self, Display, Formatter};

use serde::{Serialize, Serializer};
use serde_json::{Map, Value};

/// The longest text one value (a number, a length, a color, an easing, a name) may be.
pub const MAX_VALUE_BYTES: usize = 128;
/// The most path data one path may hold (build plan §B.4).
pub const MAX_PATH_BYTES: usize = 8 * 1024;
/// The most layers in a shadow list (build plan §B.3).
pub const MAX_SHADOWS: usize = 6;
/// The most stops in a gradient.
pub const MAX_GRADIENT_STOPS: usize = 8;
/// The longest token name, asset id or font family, in bytes.
pub const MAX_NAME_BYTES: usize = 64;
/// The width and height of a radial ellipse, in percent (contract `gradient.kinds.radial.size`).
pub const RADIAL_SIZE: Bounds = Bounds::new(1.0, 200.0);
/// The centre of a radial gradient, in percent: it may lie outside the box, as today's ambient
/// wash does (contract `gradient.kinds.radial.at`).
pub const RADIAL_AT: Bounds = Bounds::new(-50.0, 150.0);
/// The centre of a conic gradient and the position of a stop, in percent.
pub const GRADIENT_POSITION: Bounds = Bounds::new(0.0, 100.0);

/// Why a value was refused. It holds no input text, so it can be shown and logged as it is.
#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
pub enum ValueError {
    #[error("the value is longer than {max} bytes")]
    TooLong { max: usize },
    #[error("the value holds {0}, which a theme value may not")]
    Forbidden(Forbidden),
    #[error("the value is not a valid {0}")]
    Invalid(ValueKind),
    #[error("a number is not finite")]
    NotFinite,
    #[error("a number is written with an exponent")]
    Exponent,
    #[error("a number is outside {min} to {max}")]
    OutOfBounds { min: f64, max: f64 },
    #[error("the value has more than {max} entries")]
    TooMany { max: usize },
    #[error("a token reference has no CSS variable")]
    UnknownToken,
}

impl ValueError {
    /// The refusal code of spec §6.6 that this error answers.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::TooLong { .. } => "too_large",
            Self::OutOfBounds { .. } | Self::TooMany { .. } => "out_of_bounds",
            Self::Forbidden(_)
            | Self::Invalid(_)
            | Self::NotFinite
            | Self::Exponent
            | Self::UnknownToken => "invalid_value",
        }
    }
}

/// A construct no theme value may hold, whatever its type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Forbidden {
    /// A call of a function the value's grammar does not name: `url(`, `expression(`, `var(`.
    Function,
    /// `@`, which starts an at-rule such as `@import`.
    AtRule,
    /// `/*`, which starts a comment.
    Comment,
    /// `\`, which starts an escape.
    Backslash,
    /// `;`, which ends a declaration.
    Semicolon,
    /// `{` or `}` outside one whole `{group.name}` token reference.
    Brace,
    /// A quote, which opens a string.
    Quote,
    /// `!`, which starts `!important`.
    Bang,
    /// `<` or `>`, which could close a style element.
    AngleBracket,
    /// A path or an address where an asset id belongs.
    Address,
    /// A control character other than tab and line breaks, or a character outside ASCII.
    Character,
}

impl Display for Forbidden {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Function => "a function call",
            Self::AtRule => "an at-rule",
            Self::Comment => "a comment",
            Self::Backslash => "a backslash escape",
            Self::Semicolon => "a semicolon",
            Self::Brace => "a brace",
            Self::Quote => "a quote",
            Self::Bang => "an exclamation mark",
            Self::AngleBracket => "an angle bracket",
            Self::Address => "a path or an address",
            Self::Character => "a control or non-ASCII character",
        })
    }
}

/// The type a refused value was read as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueKind {
    Number,
    Length,
    Time,
    Color,
    TokenRef,
    Easing,
    Shadow,
    Gradient,
    FontFamily,
    FontWeight,
    FontAxes,
    PathData,
    AssetId,
}

impl Display for ValueKind {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Number => "number",
            Self::Length => "length",
            Self::Time => "time",
            Self::Color => "color",
            Self::TokenRef => "token reference",
            Self::Easing => "easing",
            Self::Shadow => "shadow list",
            Self::Gradient => "gradient",
            Self::FontFamily => "font family",
            Self::FontWeight => "font weight",
            Self::FontAxes => "font variation",
            Self::PathData => "path data",
            Self::AssetId => "asset id",
        })
    }
}

const SCALE: i64 = 10_000;
/// The largest magnitude of any theme number; no bound of the contract comes near it.
const MAX_MAGNITUDE: i64 = 1_000_000;
const MAGNITUDE: ValueError = ValueError::OutOfBounds {
    min: -(MAX_MAGNITUDE as f64),
    max: MAX_MAGNITUDE as f64,
};

/// A number with up to four decimals, kept as a whole count of ten-thousandths so that it is
/// written and read back exactly. A fifth decimal rounds half away from zero.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Decimal(i64);

impl Decimal {
    pub const ZERO: Self = Self(0);
    pub const ONE: Self = Self(SCALE);

    /// A whole number.
    #[must_use]
    pub const fn from_int(n: i32) -> Self {
        Self(n as i64 * SCALE)
    }

    /// Rounds a finite number to four decimals.
    pub fn from_f64(value: f64) -> Result<Self, ValueError> {
        if !value.is_finite() {
            return Err(ValueError::NotFinite);
        }
        if value.abs() > MAX_MAGNITUDE as f64 {
            return Err(MAGNITUDE);
        }
        Ok(Self((value * SCALE as f64).round() as i64))
    }

    #[must_use]
    pub fn to_f64(self) -> f64 {
        self.0 as f64 / SCALE as f64
    }

    const fn is_whole(self) -> bool {
        self.0 % SCALE == 0
    }

    /// `self` percent of `full`.
    const fn percent_of(self, full: Self) -> Self {
        let (n, d) = (self.0 * full.0, 100 * SCALE);
        Self(if n >= 0 {
            (n + d / 2) / d
        } else {
            (n - d / 2) / d
        })
    }
}

impl Display for Decimal {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let sign = if self.0 < 0 { "-" } else { "" };
        let (whole, frac) = (
            self.0.unsigned_abs() / 10_000,
            self.0.unsigned_abs() % 10_000,
        );
        if frac == 0 {
            write!(f, "{sign}{whole}")
        } else {
            let digits = format!("{frac:04}");
            write!(f, "{sign}{whole}.{}", digits.trim_end_matches('0'))
        }
    }
}

/// A whole number serializes as an integer, any other as a float that reads back exactly.
impl Serialize for Decimal {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.is_whole() {
            serializer.serialize_i64(self.0 / SCALE)
        } else {
            serializer.serialize_f64(self.to_f64())
        }
    }
}

/// Inclusive bounds for a number, in the unit of its property, as the caller or the contract
/// gives them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub min: f64,
    pub max: f64,
}

impl Bounds {
    #[must_use]
    pub const fn new(min: f64, max: f64) -> Self {
        Self { min, max }
    }

    fn check(self, value: Decimal) -> Result<Decimal, ValueError> {
        let v = value.to_f64();
        if v >= self.min && v <= self.max {
            Ok(value)
        } else {
            Err(ValueError::OutOfBounds {
                min: self.min,
                max: self.max,
            })
        }
    }
}

const UNIT: Bounds = Bounds::new(0.0, 1.0);

/// Reads numbers off ASCII text: an optional sign, then digits with an optional fraction.
/// An exponent is refused.
struct Lexer<'a> {
    text: &'a str,
    at: usize,
    kind: ValueKind,
}

impl<'a> Lexer<'a> {
    const fn new(text: &'a str, kind: ValueKind) -> Self {
        Self { text, at: 0, kind }
    }

    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn rest(&self) -> &'a str {
        self.text.get(self.at..).unwrap_or_default()
    }

    fn skip_separators(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r' | b',')) {
            self.at += 1;
        }
    }

    fn digit(&mut self) -> Option<i64> {
        let d = self.peek().filter(u8::is_ascii_digit)?;
        self.at += 1;
        Some(i64::from(d - b'0'))
    }

    fn number(&mut self) -> Result<Decimal, ValueError> {
        let negative = self.peek() == Some(b'-');
        if matches!(self.peek(), Some(b'-' | b'+')) {
            self.at += 1;
        }
        let (mut whole, mut frac, mut places, mut any) = (0_i64, 0_i64, 0_u32, false);
        while let Some(d) = self.digit() {
            whole = whole * 10 + d;
            any = true;
            if whole > MAX_MAGNITUDE {
                return Err(MAGNITUDE);
            }
        }
        if self.peek() == Some(b'.') {
            self.at += 1;
            while let Some(d) = self.digit() {
                any = true;
                if places < 5 {
                    frac = frac * 10 + d;
                    places += 1;
                }
            }
        }
        if !any {
            return Err(ValueError::Invalid(self.kind));
        }
        let exponent = matches!(self.peek(), Some(b'e' | b'E'))
            && matches!(
                self.text.as_bytes().get(self.at + 1),
                Some(b'0'..=b'9' | b'+' | b'-')
            );
        if exponent {
            return Err(ValueError::Exponent);
        }
        let ticks = whole * SCALE + (frac * 10_i64.pow(5 - places) + 5) / 10;
        Ok(Decimal(if negative { -ticks } else { ticks }))
    }

    /// A single `0` or `1`, as the flags of an arc are written.
    fn flag(&mut self) -> Result<Decimal, ValueError> {
        self.skip_separators();
        match self.peek() {
            Some(b'0') => self.at += 1,
            Some(b'1') => {
                self.at += 1;
                return Ok(Decimal::ONE);
            }
            Some(_) | None => return Err(ValueError::Invalid(self.kind)),
        }
        Ok(Decimal::ZERO)
    }
}

/// The checks every text value meets before its grammar runs. It refuses, by name, what could
/// leave a CSS value or fetch something: over-long text, control characters other than tab and
/// line breaks (which the path grammar allows and no value ever writes back), non-ASCII,
/// quotes, `;`, `!`, `<`, `>`, `@`, backslashes, comments, braces outside one whole token
/// reference, and a call of any function that `functions` does not name.
fn screen(text: &str, max: usize, functions: &[&str], refs: bool) -> Result<(), ValueError> {
    if text.len() > max {
        return Err(ValueError::TooLong { max });
    }
    let bytes = text.as_bytes();
    let mut in_ref = false;
    for (i, &c) in bytes.iter().enumerate() {
        let refused = match c {
            b'\\' => Forbidden::Backslash,
            b';' => Forbidden::Semicolon,
            b'@' => Forbidden::AtRule,
            b'"' | b'\'' | b'`' => Forbidden::Quote,
            b'!' => Forbidden::Bang,
            b'<' | b'>' => Forbidden::AngleBracket,
            b'/' if bytes.get(i + 1) == Some(&b'*') => Forbidden::Comment,
            b'{' if refs && !in_ref => {
                in_ref = true;
                continue;
            }
            b'}' if in_ref => {
                in_ref = false;
                continue;
            }
            b'{' | b'}' => Forbidden::Brace,
            b'(' if !functions
                .iter()
                .any(|f| f.eq_ignore_ascii_case(name_before(text, i))) =>
            {
                Forbidden::Function
            }
            0x20..=0x7e | b'\t' | b'\n' | b'\r' => continue,
            _ => Forbidden::Character,
        };
        return Err(ValueError::Forbidden(refused));
    }
    if in_ref {
        Err(ValueError::Forbidden(Forbidden::Brace))
    } else {
        Ok(())
    }
}

/// The identifier that ends at `end`, as a function name before its `(`.
fn name_before(text: &str, end: usize) -> &str {
    let head = text.as_bytes().get(..end).unwrap_or_default();
    let start = head
        .iter()
        .rposition(|c| !(c.is_ascii_alphanumeric() || *c == b'-'))
        .map_or(0, |p| p + 1);
    text.get(start..end).unwrap_or_default()
}

/// A screened number and the unit written after it. `NaN` and the infinities are refused.
fn scalar(text: &str, kind: ValueKind) -> Result<(Decimal, &str), ValueError> {
    screen(text, MAX_VALUE_BYTES, &[], false)?;
    let t = text.trim();
    let word = t.trim_start_matches(['+', '-']);
    if ["nan", "inf", "infinity"]
        .iter()
        .any(|w| word.eq_ignore_ascii_case(w))
    {
        return Err(ValueError::NotFinite);
    }
    let mut lexer = Lexer::new(t, kind);
    Ok((lexer.number()?, lexer.rest()))
}

/// A JSON number, or text read by [`scalar`].
fn json_scalar(value: &Value, kind: ValueKind) -> Result<(Decimal, &str), ValueError> {
    match value {
        Value::Number(n) => Ok((
            Decimal::from_f64(n.as_f64().ok_or(ValueError::Invalid(kind))?)?,
            "",
        )),
        Value::String(text) => scalar(text, kind),
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => {
            Err(ValueError::Invalid(kind))
        }
    }
}

/// A number and nothing else, inside a value that was already screened.
fn exact(token: &str, kind: ValueKind) -> Result<Decimal, ValueError> {
    let mut lexer = Lexer::new(token.trim(), kind);
    let n = lexer.number()?;
    if lexer.rest().is_empty() {
        Ok(n)
    } else {
        Err(ValueError::Invalid(kind))
    }
}

fn with_unit(
    (n, unit): (Decimal, &str),
    want: &str,
    kind: ValueKind,
    bounds: Bounds,
) -> Result<Decimal, ValueError> {
    if unit.is_empty() || unit == want {
        bounds.check(n)
    } else {
        Err(ValueError::Invalid(kind))
    }
}

/// Splits `name(inner)` when the text is one call with no nested parentheses.
fn call(text: &str) -> Option<(&str, &str)> {
    let (name, rest) = text.split_once('(')?;
    let inner = rest.strip_suffix(')')?;
    (!inner.contains(['(', ')'])).then_some((name, inner))
}

/// The text of a JSON string, for the types that are written as text.
fn json_text(value: &Value, kind: ValueKind) -> Result<&str, ValueError> {
    value.as_str().ok_or(ValueError::Invalid(kind))
}

/// The fields of a JSON object, refusing any name outside `allowed`.
fn fields<'a>(
    value: &'a Value,
    allowed: &[&str],
    kind: ValueKind,
) -> Result<&'a Map<String, Value>, ValueError> {
    match value.as_object() {
        Some(map) if map.keys().all(|k| allowed.contains(&k.as_str())) => Ok(map),
        Some(_) | None => Err(ValueError::Invalid(kind)),
    }
}

fn list(value: &Value, max: usize, kind: ValueKind) -> Result<&[Value], ValueError> {
    let items = value
        .as_array()
        .map(Vec::as_slice)
        .ok_or(ValueError::Invalid(kind))?;
    if items.len() > max {
        Err(ValueError::TooMany { max })
    } else {
        Ok(items)
    }
}

/// A lowercase name: a letter, then letters, digits, `-` and `_`.
fn is_name(text: &str) -> bool {
    text.len() <= MAX_NAME_BYTES
        && text.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && text
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'_')
}

/// Reads a plain number inside `bounds`.
pub fn parse_number(text: &str, bounds: Bounds) -> Result<Decimal, ValueError> {
    with_unit(
        scalar(text, ValueKind::Number)?,
        "",
        ValueKind::Number,
        bounds,
    )
}

/// Reads a JSON number, or a number written as text, inside `bounds`.
pub fn number_from_json(value: &Value, bounds: Bounds) -> Result<Decimal, ValueError> {
    with_unit(
        json_scalar(value, ValueKind::Number)?,
        "",
        ValueKind::Number,
        bounds,
    )
}

/// The unit of a length property.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LengthUnit {
    Px,
    Rem,
    Percent,
}

impl LengthUnit {
    const fn suffix(self) -> &'static str {
        match self {
            Self::Px => "px",
            Self::Rem => "rem",
            Self::Percent => "%",
        }
    }
}

/// A length in the unit of its property.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Length {
    pub value: Decimal,
    pub unit: LengthUnit,
}

impl Length {
    /// Reads `12`, `12px`, `0.75rem` or `50%`. A bare number takes the property's unit; a
    /// written unit must be that unit. `bounds` are in that unit.
    pub fn parse(text: &str, unit: LengthUnit, bounds: Bounds) -> Result<Self, ValueError> {
        let value = with_unit(
            scalar(text, ValueKind::Length)?,
            unit.suffix(),
            ValueKind::Length,
            bounds,
        )?;
        Ok(Self { value, unit })
    }

    /// As [`Length::parse`], from a JSON number or string.
    pub fn from_json(value: &Value, unit: LengthUnit, bounds: Bounds) -> Result<Self, ValueError> {
        let value = with_unit(
            json_scalar(value, ValueKind::Length)?,
            unit.suffix(),
            ValueKind::Length,
            bounds,
        )?;
        Ok(Self { value, unit })
    }
}

impl Display for Length {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", self.value, self.unit.suffix())
    }
}

/// A time in milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Time(pub Decimal);

impl Time {
    /// Reads `120` or `120ms` inside `bounds`, in milliseconds.
    pub fn parse(text: &str, bounds: Bounds) -> Result<Self, ValueError> {
        with_unit(
            scalar(text, ValueKind::Time)?,
            "ms",
            ValueKind::Time,
            bounds,
        )
        .map(Self)
    }

    /// As [`Time::parse`], from a JSON number or string.
    pub fn from_json(value: &Value, bounds: Bounds) -> Result<Self, ValueError> {
        with_unit(
            json_scalar(value, ValueKind::Time)?,
            "ms",
            ValueKind::Time,
            bounds,
        )
        .map(Self)
    }
}

impl Display for Time {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}ms", self.0)
    }
}

/// Which names a token reference reaches: the contract's tokens or the theme's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RefGroup {
    Color,
    Custom,
}

/// `{color.<token>}` or `{custom.<name>}`. The name is checked; whether it exists is the
/// caller's question.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TokenRef {
    group: RefGroup,
    name: String,
}

impl TokenRef {
    /// Reads `{color.primary}` or `{custom.glow}`.
    pub fn parse(text: &str) -> Result<Self, ValueError> {
        const INVALID: ValueError = ValueError::Invalid(ValueKind::TokenRef);
        screen(text, MAX_VALUE_BYTES, &[], true)?;
        let inner = text
            .trim()
            .strip_prefix('{')
            .and_then(|t| t.strip_suffix('}'))
            .ok_or(INVALID)?;
        let (group, name) = match inner.split_once('.') {
            Some(("color", name)) => (RefGroup::Color, name),
            Some(("custom", name)) => (RefGroup::Custom, name),
            Some(_) | None => return Err(INVALID),
        };
        if !is_name(name) {
            return Err(INVALID);
        }
        Ok(Self {
            group,
            name: name.to_owned(),
        })
    }

    #[must_use]
    pub const fn group(&self) -> RefGroup {
        self.group
    }

    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl Display for TokenRef {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let group = match self.group {
            RefGroup::Color => "color",
            RefGroup::Custom => "custom",
        };
        write!(f, "{{{group}.{}}}", self.name)
    }
}

/// A CSS custom property as the host names it from the contract: `--` and a lowercase name.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CssVar(String);

impl CssVar {
    pub fn new(name: &str) -> Result<Self, ValueError> {
        match name.strip_prefix("--") {
            Some(rest) if is_name(rest) => Ok(Self(name.to_owned())),
            Some(_) | None => Err(ValueError::UnknownToken),
        }
    }
}

impl Display for CssVar {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Gives the CSS variable of a token reference, from the contract or the theme's custom
/// tokens; `None` when the name is unknown.
pub type VarOf<'a> = &'a dyn Fn(&TokenRef) -> Option<CssVar>;

/// A color in OKLCH with an alpha.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Oklch {
    pub l: Decimal,
    pub c: Decimal,
    pub h: Decimal,
    pub alpha: Decimal,
}

impl Oklch {
    /// A gray has hue 0 and a full turn is 0, so that one color has one form.
    fn new(l: Decimal, c: Decimal, h: Decimal, alpha: Decimal) -> Self {
        let h = if c == Decimal::ZERO {
            Decimal::ZERO
        } else {
            Decimal(h.0.rem_euclid(360 * SCALE))
        };
        Self { l, c, h, alpha }
    }
}

impl Display for Oklch {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "oklch({} {} {}", self.l, self.c, self.h)?;
        if self.alpha != Decimal::ONE {
            write!(f, " / {}", self.alpha)?;
        }
        f.write_str(")")
    }
}

/// A color: OKLCH plus alpha, or a token reference with an optional alpha.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Color {
    Oklch(Oklch),
    Ref {
        token: TokenRef,
        alpha: Option<Decimal>,
    },
}

const INVALID_COLOR: ValueError = ValueError::Invalid(ValueKind::Color);

impl Color {
    /// Reads `oklch(L C H [/ A])`, `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, `rgb()` or `rgba()`
    /// with or without commas, `transparent`, and `{color.<token>}` or `{custom.<name>}` with an
    /// optional `/ A`. Everything but a reference is stored as OKLCH.
    pub fn parse(text: &str) -> Result<Self, ValueError> {
        screen(text, MAX_VALUE_BYTES, &["oklch", "rgb", "rgba"], true)?;
        let t = text.trim();
        if t.starts_with('{') {
            let (token, rest) = t.split_once('}').ok_or(INVALID_COLOR)?;
            let token = TokenRef::parse(&format!("{token}}}"))?;
            let alpha = match rest.trim() {
                "" => None,
                rest => Some(channel(
                    rest.strip_prefix('/').ok_or(INVALID_COLOR)?,
                    Decimal::ONE,
                    UNIT,
                )?),
            };
            return Ok(Self::Ref { token, alpha });
        }
        if t.eq_ignore_ascii_case("transparent") {
            return Ok(Self::Oklch(Oklch::new(
                Decimal::ZERO,
                Decimal::ZERO,
                Decimal::ZERO,
                Decimal::ZERO,
            )));
        }
        if let Some(hex) = t.strip_prefix('#') {
            return hex_color(hex).map(Self::Oklch);
        }
        let (name, inner) = call(t).ok_or(INVALID_COLOR)?;
        let (main, alpha) = match inner.split_once('/') {
            Some((main, alpha)) => (main, Some(alpha)),
            None => (inner, None),
        };
        let parts: Vec<&str> = main
            .split([',', ' ', '\t', '\n', '\r'])
            .filter(|p| !p.is_empty())
            .collect();
        if !(3..=4).contains(&parts.len()) {
            return Err(INVALID_COLOR);
        }
        let alpha = match (alpha, parts.get(3).copied()) {
            (None, None) => Decimal::ONE,
            (Some(a), None) | (None, Some(a)) => channel(a, Decimal::ONE, UNIT)?,
            (Some(_), Some(_)) => return Err(INVALID_COLOR),
        };
        let lower = name.to_ascii_lowercase();
        match (lower.as_str(), parts.as_slice()) {
            ("oklch", [l, c, h]) => {
                let hue = h.strip_suffix("deg").unwrap_or(h);
                Ok(Self::Oklch(Oklch::new(
                    channel(l, Decimal::ONE, UNIT)?,
                    channel(c, Decimal(4_000), Bounds::new(0.0, 0.5))?,
                    channel(hue, Decimal::ZERO, Bounds::new(0.0, 360.0))?,
                    alpha,
                )))
            }
            ("rgb" | "rgba", [r, g, b] | [r, g, b, _]) => {
                let byte = |t: &str| channel(t, Decimal::from_int(255), Bounds::new(0.0, 255.0));
                srgb_to_oklch(
                    [byte(r)?, byte(g)?, byte(b)?].map(|c| c.to_f64() / 255.0),
                    alpha,
                )
                .map(Self::Oklch)
            }
            _ => Err(INVALID_COLOR),
        }
    }

    /// The CSS for this color. A reference becomes `var(--x)`, or a `color-mix` with
    /// transparent when it has an alpha.
    pub fn to_css(&self, var_of: VarOf<'_>) -> Result<String, ValueError> {
        match self {
            Self::Oklch(color) => Ok(color.to_string()),
            Self::Ref { token, alpha } => {
                let var = var_of(token).ok_or(ValueError::UnknownToken)?;
                Ok(match alpha {
                    None => format!("var({var})"),
                    Some(a) => format!(
                        "color-mix(in oklab, var({var}) {}%, transparent)",
                        Decimal(a.0 * 100)
                    ),
                })
            }
        }
    }
}

impl Display for Color {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Oklch(color) => color.fmt(f),
            Self::Ref { token, alpha: None } => token.fmt(f),
            Self::Ref {
                token,
                alpha: Some(a),
            } => write!(f, "{token} / {a}"),
        }
    }
}

/// Serializes to its theme form, the text [`Color::parse`] reads.
impl Serialize for Color {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

/// One color channel: a number, or a percentage of `full`.
fn channel(token: &str, full: Decimal, bounds: Bounds) -> Result<Decimal, ValueError> {
    let token = token.trim();
    let value = match token.strip_suffix('%') {
        Some(pct) if full != Decimal::ZERO => exact(pct, ValueKind::Color)?.percent_of(full),
        Some(_) => return Err(INVALID_COLOR),
        None => exact(token, ValueKind::Color)?,
    };
    bounds.check(value)
}

fn hex_color(hex: &str) -> Result<Oklch, ValueError> {
    let nibble = |i: usize| {
        hex.as_bytes()
            .get(i)
            .and_then(|c| char::from(*c).to_digit(16))
            .ok_or(INVALID_COLOR)
    };
    let wide = match hex.len() {
        3 | 4 => false,
        6 | 8 => true,
        _ => return Err(INVALID_COLOR),
    };
    let mut channels = [255_u32; 4];
    for (k, slot) in
        channels
            .iter_mut()
            .enumerate()
            .take(if wide { hex.len() / 2 } else { hex.len() })
    {
        *slot = if wide {
            nibble(2 * k)? * 16 + nibble(2 * k + 1)?
        } else {
            nibble(k)? * 17
        };
    }
    let [r, g, b, a] = channels.map(|c| f64::from(c) / 255.0);
    srgb_to_oklch([r, g, b], Decimal::from_f64(a)?)
}

/// sRGB channels from 0 to 1 to OKLCH (Björn Ottosson's matrices), rounded to four decimals.
fn srgb_to_oklch(rgb: [f64; 3], alpha: Decimal) -> Result<Oklch, ValueError> {
    let [r, g, b] = rgb.map(|c| {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    });
    let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b).cbrt();
    let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
    let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
    let ok_l = 0.210_454_255_3 * l + 0.793_617_785_0 * m - 0.004_072_046_8 * s;
    let ok_a = 1.977_998_495_1 * l - 2.428_592_205_0 * m + 0.450_593_709_9 * s;
    let ok_b = 0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766_0 * s;
    let hue = ok_b.atan2(ok_a).to_degrees().rem_euclid(360.0);
    let lightness = UNIT.check(Decimal::from_f64(ok_l)?)?;
    Ok(Oklch::new(
        lightness,
        Decimal::from_f64(ok_a.hypot(ok_b))?,
        Decimal::from_f64(hue)?,
        alpha,
    ))
}

/// A timing function.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Easing {
    Linear,
    Ease,
    EaseIn,
    EaseOut,
    EaseInOut,
    /// `x1 y1 x2 y2`: x from 0 to 1, y from -1 to 2.
    CubicBezier([Decimal; 4]),
    /// 1 to 32 steps.
    Steps(u8),
}

impl Easing {
    pub fn parse(text: &str) -> Result<Self, ValueError> {
        const INVALID: ValueError = ValueError::Invalid(ValueKind::Easing);
        screen(text, MAX_VALUE_BYTES, &["cubic-bezier", "steps"], false)?;
        let t = text.trim().to_ascii_lowercase();
        let keyword = [
            ("linear", Self::Linear),
            ("ease", Self::Ease),
            ("ease-in", Self::EaseIn),
            ("ease-out", Self::EaseOut),
            ("ease-in-out", Self::EaseInOut),
        ];
        if let Some((_, easing)) = keyword.iter().find(|(name, _)| *name == t) {
            return Ok(*easing);
        }
        let (name, inner) = call(&t).ok_or(INVALID)?;
        let n: Vec<Decimal> = inner
            .split(',')
            .map(|p| exact(p, ValueKind::Easing))
            .collect::<Result<_, _>>()?;
        let (x, y) = (Bounds::new(0.0, 1.0), Bounds::new(-1.0, 2.0));
        match (name, n.as_slice()) {
            ("cubic-bezier", &[x1, y1, x2, y2]) => Ok(Self::CubicBezier([
                x.check(x1)?,
                y.check(y1)?,
                x.check(x2)?,
                y.check(y2)?,
            ])),
            ("steps", &[steps]) if steps.is_whole() => {
                let steps = Bounds::new(1.0, 32.0).check(steps)?;
                u8::try_from(steps.0 / SCALE)
                    .map(Self::Steps)
                    .map_err(|_| INVALID)
            }
            _ => Err(INVALID),
        }
    }
}

impl Display for Easing {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Linear => f.write_str("linear"),
            Self::Ease => f.write_str("ease"),
            Self::EaseIn => f.write_str("ease-in"),
            Self::EaseOut => f.write_str("ease-out"),
            Self::EaseInOut => f.write_str("ease-in-out"),
            Self::CubicBezier([a, b, c, d]) => write!(f, "cubic-bezier({a}, {b}, {c}, {d})"),
            Self::Steps(n) => write!(f, "steps({n})"),
        }
    }
}

/// One shadow layer, lengths in px. Serializes to its theme form.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
pub struct Shadow {
    pub x: Decimal,
    pub y: Decimal,
    pub blur: Decimal,
    pub spread: Decimal,
    pub color: Color,
    pub inset: bool,
}

/// Up to six shadow layers; empty is no shadow. Serializes to its theme form.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct ShadowList(pub Vec<Shadow>);

impl ShadowList {
    /// Reads an array of `{ x, y, blur, spread, color, inset }`: offsets and spread from -32 to
    /// 32 px, blur from 0 to 96 px, a color, and `inset` true or false. Lengths default to 0.
    pub fn from_json(value: &Value) -> Result<Self, ValueError> {
        const KIND: ValueKind = ValueKind::Shadow;
        let px = |map: &Map<String, Value>, key: &str, bounds: Bounds| {
            map.get(key).map_or(Ok(Decimal::ZERO), |v| {
                Length::from_json(v, LengthUnit::Px, bounds).map(|l| l.value)
            })
        };
        let (offset, blur) = (Bounds::new(-32.0, 32.0), Bounds::new(0.0, 96.0));
        let layer = |layer: &Value| -> Result<Shadow, ValueError> {
            let map = fields(layer, &["x", "y", "blur", "spread", "color", "inset"], KIND)?;
            let inset = match map.get("inset") {
                None => false,
                Some(v) => v.as_bool().ok_or(ValueError::Invalid(KIND))?,
            };
            Ok(Shadow {
                x: px(map, "x", offset)?,
                y: px(map, "y", offset)?,
                blur: px(map, "blur", blur)?,
                spread: px(map, "spread", offset)?,
                color: color_field(map, KIND)?,
                inset,
            })
        };
        let layers = list(value, MAX_SHADOWS, KIND)?.iter().map(layer);
        layers.collect::<Result<_, _>>().map(Self)
    }

    pub fn to_css(&self, var_of: VarOf<'_>) -> Result<String, ValueError> {
        let mut layers = Vec::with_capacity(self.0.len());
        for s in &self.0 {
            let inset = if s.inset { "inset " } else { "" };
            let color = s.color.to_css(var_of)?;
            let (x, y, blur, spread) = (s.x, s.y, s.blur, s.spread);
            layers.push(format!("{inset}{x}px {y}px {blur}px {spread}px {color}"));
        }
        Ok(if layers.is_empty() {
            "none".to_owned()
        } else {
            layers.join(", ")
        })
    }
}

fn color_field(map: &Map<String, Value>, kind: ValueKind) -> Result<Color, ValueError> {
    Color::parse(json_text(map.get("color").unwrap_or(&Value::Null), kind)?)
}

/// The ending shape of a radial gradient.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RadialShape {
    Ellipse,
    Circle,
}

/// The kind of a gradient; positions are percentages and angles degrees.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum GradientShape {
    Linear {
        angle: Decimal,
    },
    Radial {
        shape: RadialShape,
        /// The width and height of an ellipse; missing, it reaches the farthest corner.
        #[serde(skip_serializing_if = "Option::is_none")]
        size: Option<[Decimal; 2]>,
        at: [Decimal; 2],
    },
    Conic {
        angle: Decimal,
        at: [Decimal; 2],
    },
}

/// A color stop, with its position in percent when one is given.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
pub struct GradientStop {
    pub color: Color,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<Decimal>,
}

/// A linear, radial or conic gradient of 2 to 8 stops. Serializes to its theme form.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
pub struct Gradient {
    #[serde(flatten)]
    pub shape: GradientShape,
    pub stops: Vec<GradientStop>,
}

impl Gradient {
    /// Reads `{ kind: linear, angle?, stops }`, `{ kind: radial, shape?: ellipse | circle,
    /// size?: [w, h], at?: [x, y], stops }` or `{ kind: conic, angle?, at?, stops }`, each stop
    /// `{ color, at? }`. Angles run from 0 to 360 (linear defaults to 180). The centre is the
    /// middle by default; a radial one may lie from -50 to 150 percent, a conic one from 0 to
    /// 100. Only an ellipse takes a size, each side from 1 to 200 percent.
    pub fn from_json(value: &Value) -> Result<Self, ValueError> {
        const KIND: ValueKind = ValueKind::Gradient;
        const INVALID: ValueError = ValueError::Invalid(KIND);
        let map = fields(
            value,
            &["kind", "angle", "shape", "size", "at", "stops"],
            KIND,
        )?;
        let angle = |default: i32| {
            let degrees = Bounds::new(0.0, 360.0);
            (map.get("angle")).map_or(Ok(Decimal::from_int(default)), |a| {
                number_from_json(a, degrees)
            })
        };
        let pair = |key: &str, bounds: Bounds| match map.get(key).map(|a| list(a, 2, KIND)) {
            None => Ok(None),
            Some(Ok([x, y])) => Ok(Some([
                number_from_json(x, bounds)?,
                number_from_json(y, bounds)?,
            ])),
            Some(Ok(_)) => Err(INVALID),
            Some(Err(e)) => Err(e),
        };
        let middle = [Decimal::from_int(50); 2];
        let kind = map.get("kind").and_then(Value::as_str);
        let (has_angle, has_at) = (map.contains_key("angle"), map.contains_key("at"));
        let has_size = map.contains_key("size");
        let shape = match (kind, map.get("shape").map(Value::as_str)) {
            (Some("linear"), None) if !has_at && !has_size => {
                GradientShape::Linear { angle: angle(180)? }
            }
            (Some("radial"), None | Some(Some("ellipse"))) if !has_angle => GradientShape::Radial {
                shape: RadialShape::Ellipse,
                size: pair("size", RADIAL_SIZE)?,
                at: pair("at", RADIAL_AT)?.unwrap_or(middle),
            },
            (Some("radial"), Some(Some("circle"))) if !has_angle && !has_size => {
                GradientShape::Radial {
                    shape: RadialShape::Circle,
                    size: None,
                    at: pair("at", RADIAL_AT)?.unwrap_or(middle),
                }
            }
            (Some("conic"), None) if !has_size => GradientShape::Conic {
                angle: angle(0)?,
                at: pair("at", GRADIENT_POSITION)?.unwrap_or(middle),
            },
            _ => return Err(INVALID),
        };
        let pct = GRADIENT_POSITION;
        let stops = list(
            map.get("stops").unwrap_or(&Value::Null),
            MAX_GRADIENT_STOPS,
            KIND,
        )?;
        if stops.len() < 2 {
            return Err(INVALID);
        }
        let stop = |stop: &Value| -> Result<GradientStop, ValueError> {
            let map = fields(stop, &["color", "at"], KIND)?;
            let at = map
                .get("at")
                .map(|a| number_from_json(a, pct))
                .transpose()?;
            Ok(GradientStop {
                color: color_field(map, KIND)?,
                at,
            })
        };
        Ok(Self {
            shape,
            stops: stops.iter().map(stop).collect::<Result<_, _>>()?,
        })
    }

    pub fn to_css(&self, var_of: VarOf<'_>) -> Result<String, ValueError> {
        let mut css = match self.shape {
            GradientShape::Linear { angle } => format!("linear-gradient({angle}deg"),
            GradientShape::Radial {
                shape,
                size,
                at: [x, y],
            } => {
                let shape = if shape == RadialShape::Circle {
                    "circle".to_owned()
                } else if let Some([w, h]) = size {
                    format!("ellipse {w}% {h}%")
                } else {
                    "ellipse".to_owned()
                };
                format!("radial-gradient({shape} at {x}% {y}%")
            }
            GradientShape::Conic { angle, at: [x, y] } => {
                format!("conic-gradient(from {angle}deg at {x}% {y}%")
            }
        };
        for stop in &self.stops {
            css = format!("{css}, {}", stop.color.to_css(var_of)?);
            if let Some(at) = stop.at {
                css = format!("{css} {at}%");
            }
        }
        Ok(css + ")")
    }
}

/// The name of a font: letters, digits, single spaces and hyphens.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FontFamily(String);

impl FontFamily {
    pub fn parse(text: &str) -> Result<Self, ValueError> {
        screen(text, MAX_NAME_BYTES, &[], false)?;
        let ok = (text.bytes()).all(|c| c.is_ascii_alphanumeric() || c == b' ' || c == b'-')
            && !text.is_empty()
            && !text.starts_with(' ')
            && !text.ends_with(' ')
            && !text.contains("  ");
        if ok {
            Ok(Self(text.to_owned()))
        } else {
            Err(ValueError::Invalid(ValueKind::FontFamily))
        }
    }

    /// The family, always quoted.
    #[must_use]
    pub fn to_css(&self) -> String {
        format!("\"{}\"", self.0)
    }
}

impl Display for FontFamily {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A font weight from 100 to 900, a whole number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FontWeight(u16);

impl FontWeight {
    const BOUNDS: Bounds = Bounds::new(100.0, 900.0);

    pub fn parse(text: &str) -> Result<Self, ValueError> {
        Self::whole(parse_number(text, Self::BOUNDS)?)
    }

    pub fn from_json(value: &Value) -> Result<Self, ValueError> {
        Self::whole(number_from_json(value, Self::BOUNDS)?)
    }

    fn whole(n: Decimal) -> Result<Self, ValueError> {
        let weight = u16::try_from(n.0 / SCALE).ok().filter(|_| n.is_whole());
        weight
            .map(Self)
            .ok_or(ValueError::Invalid(ValueKind::FontWeight))
    }

    #[must_use]
    pub const fn get(self) -> u16 {
        self.0
    }
}

impl Display for FontWeight {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// A variation axis a theme may set (build plan §B.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FontAxis {
    Wdth,
    Wght,
    Slnt,
    Opsz,
    Ital,
}

impl FontAxis {
    const ALL: [Self; 5] = [Self::Wdth, Self::Wght, Self::Slnt, Self::Opsz, Self::Ital];

    #[must_use]
    pub const fn tag(self) -> &'static str {
        match self {
            Self::Wdth => "wdth",
            Self::Wght => "wght",
            Self::Slnt => "slnt",
            Self::Opsz => "opsz",
            Self::Ital => "ital",
        }
    }

    const fn bounds(self) -> Bounds {
        match self {
            Self::Wdth => Bounds::new(75.0, 125.0),
            Self::Wght => Bounds::new(100.0, 900.0),
            Self::Slnt => Bounds::new(-12.0, 0.0),
            Self::Opsz => Bounds::new(8.0, 144.0),
            Self::Ital => Bounds::new(0.0, 1.0),
        }
    }
}

/// Font variation settings, one value per axis, in axis order. Serializes to its theme form.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct FontAxes(pub Vec<(FontAxis, Decimal)>);

impl FontAxes {
    /// Reads `{ "wdth": 110, "wght": 650 }`. `ital` is 0 or 1.
    pub fn from_json(value: &Value) -> Result<Self, ValueError> {
        let map = fields(
            value,
            &FontAxis::ALL.map(FontAxis::tag),
            ValueKind::FontAxes,
        )?;
        let mut axes = Vec::new();
        for axis in FontAxis::ALL {
            if let Some(v) = map.get(axis.tag()) {
                let n = number_from_json(v, axis.bounds())?;
                if axis == FontAxis::Ital && !n.is_whole() {
                    return Err(ValueError::Invalid(ValueKind::FontAxes));
                }
                axes.push((axis, n));
            }
        }
        Ok(Self(axes))
    }

    /// `font-variation-settings`: `"wdth" 110, "wght" 650`, or `normal`.
    #[must_use]
    pub fn to_css(&self) -> String {
        let axes: Vec<String> = self
            .0
            .iter()
            .map(|(axis, n)| format!("\"{}\" {n}", axis.tag()))
            .collect();
        if axes.is_empty() {
            "normal".to_owned()
        } else {
            axes.join(", ")
        }
    }
}

impl Serialize for FontAxes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.0.iter().map(|(axis, n)| (axis.tag(), n)))
    }
}

/// The box every coordinate of a path must stay inside.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ViewBox {
    pub min_x: Decimal,
    pub min_y: Decimal,
    pub width: Decimal,
    pub height: Decimal,
}

impl ViewBox {
    /// A box with a positive width and height.
    pub fn new(min_x: f64, min_y: f64, width: f64, height: f64) -> Result<Self, ValueError> {
        let [min_x, min_y, width, height] = [
            Decimal::from_f64(min_x)?,
            Decimal::from_f64(min_y)?,
            Decimal::from_f64(width)?,
            Decimal::from_f64(height)?,
        ];
        if width <= Decimal::ZERO || height <= Decimal::ZERO {
            return Err(ValueError::Invalid(ValueKind::PathData));
        }
        Ok(Self {
            min_x,
            min_y,
            width,
            height,
        })
    }

    /// Whether a point is inside; the refusal names the bounds of the axis it left.
    fn holds(&self, [x, y]: [Decimal; 2]) -> Result<(), ValueError> {
        let within = |v: Decimal, min: Decimal, size: Decimal| {
            let max = Decimal(min.0 + size.0);
            if (min..=max).contains(&v) {
                Ok(())
            } else {
                Err(ValueError::OutOfBounds {
                    min: min.to_f64(),
                    max: max.to_f64(),
                })
            }
        };
        within(x, self.min_x, self.width)?;
        within(y, self.min_y, self.height)
    }
}

/// A command of the SVG path grammar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PathCommand {
    Move,
    Line,
    Horizontal,
    Vertical,
    Cubic,
    SmoothCubic,
    Quad,
    SmoothQuad,
    Arc,
    Close,
}

impl PathCommand {
    const LETTERS: [(u8, Self); 10] = [
        (b'M', Self::Move),
        (b'L', Self::Line),
        (b'H', Self::Horizontal),
        (b'V', Self::Vertical),
        (b'C', Self::Cubic),
        (b'S', Self::SmoothCubic),
        (b'Q', Self::Quad),
        (b'T', Self::SmoothQuad),
        (b'A', Self::Arc),
        (b'Z', Self::Close),
    ];

    const fn arity(self) -> usize {
        match self {
            Self::Close => 0,
            Self::Horizontal | Self::Vertical => 1,
            Self::Move | Self::Line | Self::SmoothQuad => 2,
            Self::SmoothCubic | Self::Quad => 4,
            Self::Cubic => 6,
            Self::Arc => 7,
        }
    }

    fn letter(self) -> u8 {
        Self::LETTERS
            .iter()
            .find(|(_, c)| *c == self)
            .map_or(b'Z', |(l, _)| *l)
    }
}

/// One command with its numbers; arc flags are 0 or 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PathSegment {
    pub command: PathCommand,
    pub relative: bool,
    args: [Decimal; 7],
}

impl PathSegment {
    #[must_use]
    pub fn args(&self) -> &[Decimal] {
        self.args.get(..self.command.arity()).unwrap_or_default()
    }
}

/// Path data checked against the SVG path grammar, with every point inside its box.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PathData(Vec<PathSegment>);

impl PathData {
    /// Reads `M L H V C S Q T A Z` in both cases, with implicit repeats, up to 8 KiB as read and
    /// as written back. What is drawn stays inside `view`: every end point and control point,
    /// the mirrored control point of `S` and `T`, and the extremes of every arc (so each curve,
    /// inside the hull of its control points, is inside too). Arc radii are at most the box's
    /// larger side and the rotation is from -360 to 360.
    pub fn parse(text: &str, view: ViewBox) -> Result<Self, ValueError> {
        const INVALID: ValueError = ValueError::Invalid(ValueKind::PathData);
        screen(text, MAX_PATH_BYTES, &[], false)?;
        let mut lexer = Lexer::new(text, ValueKind::PathData);
        let (mut segments, mut last) = (Vec::<PathSegment>::new(), None);
        let (mut pen, mut start) = ([Decimal::ZERO; 2], [Decimal::ZERO; 2]);
        // The last control point of a cubic and of a quadratic, which `S` and `T` mirror.
        let (mut cubic, mut quad) = (None, None);
        loop {
            lexer.skip_separators();
            let Some(c) = lexer.peek() else { break };
            let (command, relative) = if c.is_ascii_alphabetic() {
                lexer.at += 1;
                let found = PathCommand::LETTERS
                    .iter()
                    .find(|(l, _)| *l == c.to_ascii_uppercase());
                (found.ok_or(INVALID)?.1, c.is_ascii_lowercase())
            } else {
                match last {
                    Some((PathCommand::Move, relative)) => (PathCommand::Line, relative),
                    Some((PathCommand::Close, _)) | None => return Err(INVALID),
                    Some(previous) => previous,
                }
            };
            if segments.is_empty() && command != PathCommand::Move {
                return Err(INVALID);
            }
            let mut args = [Decimal::ZERO; 7];
            for (k, arg) in args.iter_mut().enumerate().take(command.arity()) {
                *arg = if command == PathCommand::Arc && (k == 3 || k == 4) {
                    lexer.flag()?
                } else {
                    lexer.skip_separators();
                    lexer.number()?
                };
            }
            let point = |x: Decimal, y: Decimal| {
                let p = if relative {
                    [Decimal(pen[0].0 + x.0), Decimal(pen[1].0 + y.0)]
                } else {
                    [x, y]
                };
                view.holds(p).map(|()| p)
            };
            let mirror = |c: Option<[Decimal; 2]>| {
                let m = c.map_or(pen, |[x, y]| {
                    [Decimal(2 * pen[0].0 - x.0), Decimal(2 * pen[1].0 - y.0)]
                });
                view.holds(m).map(|()| m)
            };
            let [a0, a1, a2, a3, a4, a5, a6] = args;
            let (next, control) = match command {
                PathCommand::Close => (start, None),
                PathCommand::Horizontal => {
                    let x = point(a0, if relative { Decimal::ZERO } else { pen[1] })?[0];
                    ([x, pen[1]], None)
                }
                PathCommand::Vertical => {
                    let y = point(if relative { Decimal::ZERO } else { pen[0] }, a0)?[1];
                    ([pen[0], y], None)
                }
                PathCommand::Move | PathCommand::Line => (point(a0, a1)?, None),
                PathCommand::SmoothQuad => {
                    let control = mirror(quad)?;
                    (point(a0, a1)?, Some(control))
                }
                PathCommand::Quad => {
                    let control = point(a0, a1)?;
                    (point(a2, a3)?, Some(control))
                }
                PathCommand::SmoothCubic => {
                    mirror(cubic)?;
                    let control = point(a0, a1)?;
                    (point(a2, a3)?, Some(control))
                }
                PathCommand::Cubic => {
                    point(a0, a1)?;
                    let control = point(a2, a3)?;
                    (point(a4, a5)?, Some(control))
                }
                PathCommand::Arc => {
                    let side = view.width.max(view.height).to_f64();
                    Bounds::new(0.0, side).check(a0)?;
                    Bounds::new(0.0, side).check(a1)?;
                    Bounds::new(-360.0, 360.0).check(a2)?;
                    let end = point(a5, a6)?;
                    arc_inside(&view, pen, end, [a0, a1, a2, a3, a4])?;
                    (end, None)
                }
            };
            let smooth = |family: [PathCommand; 2]| control.filter(|_| family.contains(&command));
            cubic = smooth([PathCommand::Cubic, PathCommand::SmoothCubic]);
            quad = smooth([PathCommand::Quad, PathCommand::SmoothQuad]);
            pen = next;
            if command == PathCommand::Move {
                start = pen;
            }
            segments.push(PathSegment {
                command,
                relative,
                args,
            });
            last = Some((command, relative));
        }
        if segments.is_empty() {
            return Err(INVALID);
        }
        // The written form repeats letters and spells `.5` as `0.5`, so it can be longer than
        // the input: a path is accepted only when what the host writes reads back.
        let path = Self(segments);
        if path.to_string().len() > MAX_PATH_BYTES {
            return Err(ValueError::TooLong {
                max: MAX_PATH_BYTES,
            });
        }
        Ok(path)
    }

    #[must_use]
    pub fn segments(&self) -> &[PathSegment] {
        &self.0
    }
}

/// Whether an arc stays inside `view`. The arc is turned into its centre form (SVG 1.1,
/// implementation notes F.6.5 and F.6.6) and each point where it is furthest left, right, up or
/// down is checked when it lies within the sweep; the end points were checked exactly.
fn arc_inside(
    view: &ViewBox,
    from: [Decimal; 2],
    to: [Decimal; 2],
    arc: [Decimal; 5],
) -> Result<(), ValueError> {
    /// Float slack for an arc that touches the edge of its box.
    const SLACK: f64 = 0.001;
    let [x1, y1, x2, y2] = [from[0], from[1], to[0], to[1]].map(Decimal::to_f64);
    let [mut rx, mut ry, rotation, large, sweep] = arc.map(Decimal::to_f64);
    if rx == 0.0 || ry == 0.0 || from == to {
        return Ok(()); // drawn as a line, or not drawn
    }
    let (sin, cos) = rotation.to_radians().sin_cos();
    let (dx, dy) = ((x1 - x2) / 2.0, (y1 - y2) / 2.0);
    let (px, py) = (cos * dx + sin * dy, cos * dy - sin * dx);
    let stretch = (px * px) / (rx * rx) + (py * py) / (ry * ry);
    if stretch > 1.0 {
        (rx, ry) = (rx * stretch.sqrt(), ry * stretch.sqrt());
    }
    let (rx2, ry2) = (rx * rx, ry * ry);
    let root = ((rx2 * ry2 - rx2 * py * py - ry2 * px * px) / (rx2 * py * py + ry2 * px * px))
        .max(0.0)
        .sqrt();
    let root = if (large == 0.0) == (sweep == 0.0) {
        -root
    } else {
        root
    };
    let (qx, qy) = (root * rx * py / ry, -root * ry * px / rx);
    let (cx, cy) = (
        cos * qx - sin * qy + (x1 + x2) / 2.0,
        sin * qx + cos * qy + (y1 + y2) / 2.0,
    );
    let start = ((py - qy) / ry).atan2((px - qx) / rx);
    let end = ((-py - qy) / ry).atan2((-px - qx) / rx);
    let tau = std::f64::consts::TAU;
    let mut delta = (end - start).rem_euclid(tau);
    if sweep == 0.0 && delta > 0.0 {
        delta -= tau;
    }
    let max =
        [view.min_x.0 + view.width.0, view.min_y.0 + view.height.0].map(|t| Decimal(t).to_f64());
    let min = [view.min_x, view.min_y].map(Decimal::to_f64);
    let turns_x = (-ry * sin).atan2(rx * cos);
    let turns_y = (ry * cos).atan2(rx * sin);
    for t in [turns_x, turns_x + tau / 2.0, turns_y, turns_y + tau / 2.0] {
        let along = if delta >= 0.0 {
            (t - start).rem_euclid(tau)
        } else {
            (start - t).rem_euclid(tau)
        };
        if along > delta.abs() {
            continue;
        }
        let (st, ct) = t.sin_cos();
        let point = [
            cx + rx * cos * ct - ry * sin * st,
            cy + rx * sin * ct + ry * cos * st,
        ];
        for axis in 0..2 {
            let (v, lo, hi) = (point[axis], min[axis], max[axis]);
            if v < lo - SLACK || v > hi + SLACK {
                return Err(ValueError::OutOfBounds { min: lo, max: hi });
            }
        }
    }
    Ok(())
}

impl Display for PathData {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        for (i, segment) in self.0.iter().enumerate() {
            let letter = segment.command.letter();
            let letter = if segment.relative {
                letter.to_ascii_lowercase()
            } else {
                letter
            };
            write!(f, "{}{}", if i == 0 { "" } else { " " }, char::from(letter))?;
            for (k, arg) in segment.args().iter().enumerate() {
                write!(f, "{}{arg}", if k == 0 { "" } else { " " })?;
            }
        }
        Ok(())
    }
}

/// The id of an asset the pack's manifest lists: a lowercase name, never a path or an address.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct AssetId(String);

impl AssetId {
    pub fn parse(text: &str) -> Result<Self, ValueError> {
        screen(text, MAX_NAME_BYTES, &[], false)?;
        if text.contains(['/', ':', '.', '?', '#', '%', '&', '=']) {
            return Err(ValueError::Forbidden(Forbidden::Address));
        }
        if is_name(text) {
            Ok(Self(text.to_owned()))
        } else {
            Err(ValueError::Invalid(ValueKind::AssetId))
        }
    }

    /// The variable the host declares for a packaged picture (spec §4.6).
    #[must_use]
    pub fn css_var(&self) -> CssVar {
        CssVar(format!("--asset-{}", self.0))
    }
}

impl Display for AssetId {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    type R = Result<(), Box<dyn std::error::Error>>;

    const WIDE: Bounds = Bounds::new(-1000.0, 1000.0);

    fn icon_box() -> Result<ViewBox, ValueError> {
        ViewBox::new(0.0, 0.0, 24.0, 24.0)
    }

    fn vars(token: &TokenRef) -> Option<CssVar> {
        CssVar::new(&format!("--{}", token.name())).ok()
    }

    fn near(value: Decimal, expected: f64) -> bool {
        (value.to_f64() - expected).abs() < 0.000_2
    }

    /// Every entry point, as the hostile table runs them: the text parsers, and each JSON
    /// `from_json` with the text where a string, a color or a number goes. `true` marks a number.
    type Parser = fn(&str) -> Result<(), ValueError>;
    const PARSERS: [(&str, bool, Parser); 22] = [
        ("number", true, |t| parse_number(t, WIDE).map(drop)),
        ("number json", true, |t| {
            number_from_json(&json!(t), WIDE).map(drop)
        }),
        ("length", true, |t| {
            Length::parse(t, LengthUnit::Px, WIDE).map(drop)
        }),
        ("length json", true, |t| {
            Length::from_json(&json!(t), LengthUnit::Px, WIDE).map(drop)
        }),
        ("time", true, |t| Time::parse(t, WIDE).map(drop)),
        ("time json", true, |t| {
            Time::from_json(&json!(t), WIDE).map(drop)
        }),
        ("weight", true, |t| FontWeight::parse(t).map(drop)),
        ("weight json", true, |t| {
            FontWeight::from_json(&json!(t)).map(drop)
        }),
        ("axes", true, |t| {
            FontAxes::from_json(&json!({ "wght": t })).map(drop)
        }),
        ("shadow x", true, |t| {
            ShadowList::from_json(&json!([{ "x": t, "color": "#000" }])).map(drop)
        }),
        ("shadow blur", true, |t| {
            ShadowList::from_json(&json!([{ "blur": t, "color": "#000" }])).map(drop)
        }),
        ("gradient angle", true, |t| {
            let stops = json!([{ "color": "#fff" }, { "color": "#000" }]);
            Gradient::from_json(&json!({ "kind": "linear", "angle": t, "stops": stops })).map(drop)
        }),
        ("gradient at", true, |t| {
            let stops = json!([{ "color": "#fff" }, { "color": "#000" }]);
            Gradient::from_json(&json!({ "kind": "radial", "at": [t, 50], "stops": stops }))
                .map(drop)
        }),
        ("stop at", true, |t| {
            let stops = json!([{ "color": "#fff", "at": t }, { "color": "#000" }]);
            Gradient::from_json(&json!({ "kind": "conic", "stops": stops })).map(drop)
        }),
        ("color", false, |t| Color::parse(t).map(drop)),
        ("shadow color", false, |t| {
            ShadowList::from_json(&json!([{ "color": t }])).map(drop)
        }),
        ("stop color", false, |t| {
            let stops = json!([{ "color": "#fff" }, { "color": t }]);
            Gradient::from_json(&json!({ "kind": "linear", "stops": stops })).map(drop)
        }),
        ("token", false, |t| TokenRef::parse(t).map(drop)),
        ("easing", false, |t| Easing::parse(t).map(drop)),
        ("font", false, |t| FontFamily::parse(t).map(drop)),
        ("path", false, |t| PathData::parse(t, icon_box()?).map(drop)),
        ("asset", false, |t| AssetId::parse(t).map(drop)),
    ];

    #[test]
    fn text_values_read_back_to_the_same_value() -> R {
        for text in ["0", "-1.5", "0.0001", "12.34567", "+3", "999.99995"] {
            let n = parse_number(text, WIDE)?;
            assert_eq!(parse_number(&n.to_string(), WIDE), Ok(n), "{text}");
        }
        for (text, unit) in [
            ("12px", LengthUnit::Px),
            ("8", LengthUnit::Px),
            ("0.75rem", LengthUnit::Rem),
            ("50%", LengthUnit::Percent),
        ] {
            let length = Length::parse(text, unit, WIDE)?;
            assert_eq!(
                Length::parse(&length.to_string(), unit, WIDE),
                Ok(length),
                "{text}"
            );
        }
        for text in ["120ms", "0", "37.5"] {
            let time = Time::parse(text, WIDE)?;
            assert_eq!(Time::parse(&time.to_string(), WIDE), Ok(time), "{text}");
        }
        let colors = [
            "oklch(0.62 0.19 259.8)",
            "OKLCH(62% 0.1 120deg / 50%)",
            "oklch(0.5 0 200)",
            "#fff",
            "#11223344",
            "#abc8",
            "rgb(255 0 0)",
            "rgba(10, 20, 30, 0.5)",
            "rgb(100% 50% 0% / 0.25)",
            "transparent",
            "{color.primary}",
            "{custom.glow} / 0.22",
            "{color.term-ansi-0}",
        ];
        for text in colors {
            let color = Color::parse(text)?;
            assert_eq!(
                Color::parse(&color.to_string()),
                Ok(color.clone()),
                "{text}"
            );
            assert_eq!(
                TokenRef::parse(text).is_ok(),
                text.starts_with('{') && !text.contains('/')
            );
        }
        for text in [
            "linear",
            "ease-in-out",
            "cubic-bezier(0.2, -0.5, 0.3, 1.6)",
            "steps(4)",
        ] {
            let easing = Easing::parse(text)?;
            assert_eq!(Easing::parse(&easing.to_string()), Ok(easing), "{text}");
        }
        for text in ["Mona Sans", "JetBrains Mono", "3270-Condensed"] {
            assert_eq!(FontFamily::parse(text)?.to_string(), text);
        }
        assert_eq!(FontWeight::parse("650")?.get(), 650);
        for text in ["grid", "brand-mark_2"] {
            assert_eq!(AssetId::parse(text)?.to_string(), text);
        }
        let paths = [
            "M0 0L24 24",
            "m2 2 l3 4 h5 v-2 c1 1 2 2 3 3 s1 1 2 2 q1 1 2 2 t3 3 a5 5 0 0 1 2 2 z",
            "M.5.5-0 3",
            "M2,2H22V22H2Z",
            "M7 12a5 5 0 1010 0",
        ];
        for text in paths {
            let path = PathData::parse(text, icon_box()?)?;
            assert_eq!(
                PathData::parse(&path.to_string(), icon_box()?),
                Ok(path.clone()),
                "{text}"
            );
        }
        Ok(())
    }

    #[test]
    fn json_values_read_back_to_the_same_value() -> R {
        let shadows = [
            json!([]),
            json!([{ "blur": 24, "color": "{color.primary} / 0.25" },
                   { "x": -2, "y": "4px", "spread": -1.5, "color": "#000", "inset": true }]),
        ];
        for value in shadows {
            let list = ShadowList::from_json(&value)?;
            assert_eq!(
                ShadowList::from_json(&serde_json::to_value(&list)?),
                Ok(list.clone())
            );
        }
        let gradients = [
            json!({ "kind": "linear", "stops": [{ "color": "#fff", "at": 0 }, { "color": "{color.primary}", "at": 100 }] }),
            json!({ "kind": "radial", "shape": "circle", "at": [30, 70.5],
                    "stops": [{ "color": "transparent" }, { "color": "oklch(0.5 0.1 120 / 0.5)" }] }),
            json!({ "kind": "conic", "angle": 45, "stops": [{ "color": "#f00" }, { "color": "#00f" }] }),
            json!({ "kind": "radial", "shape": "ellipse", "size": [70, 42], "at": [50, -14],
                    "stops": [{ "color": "#fff" }, { "color": "transparent", "at": 72 }] }),
        ];
        for value in gradients {
            let gradient = Gradient::from_json(&value)?;
            assert_eq!(
                Gradient::from_json(&serde_json::to_value(&gradient)?),
                Ok(gradient.clone())
            );
        }
        let axes = FontAxes::from_json(&json!({ "wdth": 112.5, "wght": 650, "ital": 1 }))?;
        assert_eq!(
            FontAxes::from_json(&serde_json::to_value(&axes)?),
            Ok(axes.clone())
        );
        Ok(())
    }

    #[test]
    fn values_are_stored_as_numbers_and_written_by_the_host() -> R {
        assert_eq!(parse_number("12.34567", WIDE)?.to_string(), "12.3457");
        assert_eq!(parse_number("-0.00005", WIDE)?.to_string(), "-0.0001");
        let Color::Oklch(red) = Color::parse("#ff0000")? else {
            return Err("not oklch".into());
        };
        assert!(
            near(red.l, 0.628) && near(red.c, 0.2577) && near(red.h, 29.2339),
            "{red}"
        );
        assert_eq!(Color::parse("rgb(255, 0, 0)")?, Color::Oklch(red));
        assert_eq!(Color::parse("#FFF")?.to_string(), "oklch(1 0 0)");
        assert_eq!(Color::parse("transparent")?.to_string(), "oklch(0 0 0 / 0)");
        assert_eq!(
            Color::parse("oklch(0.5 0.1 360)")?.to_string(),
            "oklch(0.5 0.1 0)"
        );
        let mixed = Color::parse("{color.primary} / 0.22")?;
        assert_eq!(
            mixed.to_css(&vars)?,
            "color-mix(in oklab, var(--primary) 22%, transparent)"
        );
        assert_eq!(mixed.to_css(&|_| None), Err(ValueError::UnknownToken));
        let shadows = ShadowList::from_json(&json!([{ "blur": 24, "color": "{color.primary}" }]))?;
        assert_eq!(shadows.to_css(&vars)?, "0px 0px 24px 0px var(--primary)");
        assert_eq!(ShadowList::default().to_css(&vars)?, "none");
        let stops =
            json!([{ "color": "#fff", "at": 0 }, { "color": "{color.primary}", "at": 100 }]);
        let gradient = Gradient::from_json(&json!({ "kind": "linear", "stops": stops }))?;
        assert_eq!(
            gradient.to_css(&vars)?,
            "linear-gradient(180deg, oklch(1 0 0) 0%, var(--primary) 100%)"
        );
        let radial =
            Gradient::from_json(&json!({ "kind": "radial", "shape": "circle", "stops": stops }))?;
        assert!(
            radial
                .to_css(&vars)?
                .starts_with("radial-gradient(circle at 50% 50%, ")
        );
        // Today's ambient wash: an ellipse of its own size, centred above the box.
        let ambient =
            json!({ "kind": "radial", "size": [70, 42], "at": [50, -14], "stops": stops });
        assert!(
            Gradient::from_json(&ambient)?
                .to_css(&vars)?
                .starts_with("radial-gradient(ellipse 70% 42% at 50% -14%, ")
        );
        for refused in [
            json!({ "kind": "radial", "shape": "circle", "size": [10, 10], "stops": stops }),
            json!({ "kind": "radial", "size": [0, 10], "stops": stops }),
            json!({ "kind": "radial", "size": [10], "stops": stops }),
            json!({ "kind": "radial", "at": [-51, 0], "stops": stops }),
            json!({ "kind": "conic", "at": [-1, 0], "stops": stops }),
            json!({ "kind": "linear", "size": [10, 10], "stops": stops }),
        ] {
            assert!(Gradient::from_json(&refused).is_err(), "{refused}");
        }
        let axes = FontAxes::from_json(&json!({ "wght": 650, "wdth": 112.5 }))?;
        assert_eq!(axes.to_css(), "\"wdth\" 112.5, \"wght\" 650");
        assert_eq!(FontAxes::default().to_css(), "normal");
        assert_eq!(FontFamily::parse("Mona Sans")?.to_css(), "\"Mona Sans\"");
        assert_eq!(
            AssetId::parse("grid")?.css_var().to_string(),
            "--asset-grid"
        );
        assert_eq!(
            Easing::parse("cubic-bezier(.2,0,0,1)")?.to_string(),
            "cubic-bezier(0.2, 0, 0, 1)"
        );
        assert_eq!(
            PathData::parse("M.5.5-0 3", icon_box()?)?.to_string(),
            "M0.5 0.5 L0 3"
        );
        Ok(())
    }

    #[test]
    fn every_bound_and_shape_rule_is_enforced() -> R {
        use ValueError::{Invalid, OutOfBounds, TooLong, TooMany};
        let px = |t: &str| Length::parse(t, LengthUnit::Px, Bounds::new(0.0, 32.0));
        assert_eq!(
            px("40px"),
            Err(OutOfBounds {
                min: 0.0,
                max: 32.0
            })
        );
        assert_eq!(px("1rem"), Err(Invalid(ValueKind::Length)));
        assert_eq!(Time::parse("3s", WIDE), Err(Invalid(ValueKind::Time)));
        assert_eq!(
            Easing::parse("steps(0)"),
            Err(OutOfBounds {
                min: 1.0,
                max: 32.0
            })
        );
        assert_eq!(
            Easing::parse("steps(33)"),
            Err(OutOfBounds {
                min: 1.0,
                max: 32.0
            })
        );
        assert_eq!(Easing::parse("steps(2.5)"), Err(Invalid(ValueKind::Easing)));
        assert_eq!(
            Easing::parse("cubic-bezier(1.5, 0, 0, 1)"),
            Err(OutOfBounds { min: 0.0, max: 1.0 })
        );
        assert_eq!(
            Easing::parse("cubic-bezier(0, 2.1, 0, 1)"),
            Err(OutOfBounds {
                min: -1.0,
                max: 2.0
            })
        );
        assert_eq!(
            Color::parse("oklch(0.5 0.1 400)"),
            Err(OutOfBounds {
                min: 0.0,
                max: 360.0
            })
        );
        assert_eq!(
            Color::parse("oklch(0.5 0.1 20 / 1.5)"),
            Err(OutOfBounds { min: 0.0, max: 1.0 })
        );
        for bad in [
            "#ff",
            "#ggg",
            "rgb(1 2)",
            "rgb(1 2 3 4 5)",
            "oklch(0.5 0.1 20 0.5)",
            "red",
        ] {
            assert_eq!(Color::parse(bad), Err(Invalid(ValueKind::Color)), "{bad}");
        }
        for bad in [
            "{color.Primary}",
            "{theme.x}",
            "{color.}",
            "{color.a.b}",
            "{custom.-x}",
        ] {
            assert_eq!(
                Color::parse(bad),
                Err(Invalid(ValueKind::TokenRef)),
                "{bad}"
            );
        }
        assert_eq!(
            ShadowList::from_json(&json!([{ "blur": 97, "color": "#000" }])),
            Err(OutOfBounds {
                min: 0.0,
                max: 96.0
            })
        );
        assert_eq!(
            ShadowList::from_json(&json!([{ "color": "#000", "z": 1 }])),
            Err(Invalid(ValueKind::Shadow))
        );
        assert_eq!(
            ShadowList::from_json(&json!([{ "blur": 2 }])),
            Err(Invalid(ValueKind::Shadow))
        );
        assert_eq!(
            ShadowList::from_json(&json!(vec![json!({ "color": "#000" }); 7])),
            Err(TooMany { max: 6 })
        );
        let stop = json!({ "color": "#000" });
        let gradient = |stops: usize| {
            Gradient::from_json(&json!({ "kind": "linear", "stops": vec![stop.clone(); stops] }))
        };
        assert_eq!(gradient(9), Err(TooMany { max: 8 }));
        assert_eq!(gradient(1), Err(Invalid(ValueKind::Gradient)));
        assert!(gradient(8).is_ok());
        let odd = json!({ "kind": "linear", "at": [1, 2], "stops": [stop, stop] });
        assert_eq!(Gradient::from_json(&odd), Err(Invalid(ValueKind::Gradient)));
        assert_eq!(
            FontWeight::parse("950"),
            Err(OutOfBounds {
                min: 100.0,
                max: 900.0
            })
        );
        assert_eq!(
            FontWeight::parse("650.5"),
            Err(Invalid(ValueKind::FontWeight))
        );
        assert_eq!(
            FontAxes::from_json(&json!({ "wdth": 130 })),
            Err(OutOfBounds {
                min: 75.0,
                max: 125.0
            })
        );
        assert_eq!(
            FontAxes::from_json(&json!({ "ital": 0.5 })),
            Err(Invalid(ValueKind::FontAxes))
        );
        assert_eq!(
            FontAxes::from_json(&json!({ "GRAD": 1 })),
            Err(Invalid(ValueKind::FontAxes))
        );
        for bad in ["Mona  Sans", " Mona", "Mona_Sans", "Mona\nSans", ""] {
            assert_eq!(
                FontFamily::parse(bad),
                Err(Invalid(ValueKind::FontFamily)),
                "{bad:?}"
            );
        }
        let path = |t: &str| PathData::parse(t, icon_box()?);
        assert_eq!(
            path("M0 0L25 0"),
            Err(OutOfBounds {
                min: 0.0,
                max: 24.0
            })
        );
        assert_eq!(
            path("M20 20l0 5"),
            Err(OutOfBounds {
                min: 0.0,
                max: 24.0
            })
        );
        assert_eq!(
            path("M2 2C30 2 4 4 5 5"),
            Err(OutOfBounds {
                min: 0.0,
                max: 24.0
            })
        );
        assert_eq!(
            path("M2 2a30 5 0 0 1 2 2"),
            Err(OutOfBounds {
                min: 0.0,
                max: 24.0
            })
        );
        for bad in [
            "L0 0",
            "M0",
            "M0 0 Z 1 1",
            "M0 0 A1 1 0 2 0 1 1",
            "M0 0e",
            "M0 0 X1 1",
            "",
        ] {
            assert_eq!(path(bad), Err(Invalid(ValueKind::PathData)), "{bad}");
        }
        assert_eq!(
            path(&"M0 0".repeat(3000)),
            Err(TooLong {
                max: MAX_PATH_BYTES
            })
        );
        assert_eq!(AssetId::parse("Grid"), Err(Invalid(ValueKind::AssetId)));
        for bad in [
            "assets/grid",
            "../grid",
            "grid.webp",
            "https:x",
            "a?b",
            "a#b",
            "a%2f",
        ] {
            assert_eq!(
                AssetId::parse(bad),
                Err(ValueError::Forbidden(Forbidden::Address)),
                "{bad}"
            );
        }
        assert_eq!(TooLong { max: 1 }.code(), "too_large");
        assert_eq!(OutOfBounds { min: 0.0, max: 1.0 }.code(), "out_of_bounds");
        assert_eq!(Invalid(ValueKind::Color).code(), "invalid_value");
        Ok(())
    }

    #[test]
    fn a_path_is_held_to_its_box_as_drawn_and_to_its_cap_as_written() -> R {
        let path = |t: &str| PathData::parse(t, icon_box()?);
        let too_long = Err(ValueError::TooLong {
            max: MAX_PATH_BYTES,
        });
        let near_cap = format!("M12 12{}", " l1 1 l-1 -1".repeat(660));
        let written = path(&near_cap)?.to_string();
        assert!(near_cap.len() > 7_900 && written.len() <= MAX_PATH_BYTES);
        assert_eq!(path(&written), path(&near_cap));
        // Minified data is written longer (letters repeated, `.5` as `0.5`): refused when read.
        let minified = format!("M12 12{}", "l.5.5-.5-.5".repeat(470));
        assert!(minified.len() < MAX_PATH_BYTES);
        assert_eq!(path(&minified), too_long);
        assert_eq!(path(&format!("M0 0{}", "Z".repeat(8_188))), too_long);
        assert_eq!(path("M2 2\nL22 22\r\n\tZ"), path("M2 2 L22 22 Z"));
        let outside = Err(ValueError::OutOfBounds {
            min: 0.0,
            max: 24.0,
        });
        let drawn_outside = [
            "M12 12Q0 0 23 23T12 12",
            "M2 2C2 2 20 2 23 12S2 22 2 22",
            "M0 12A24 24 0 1 0 0.01 12",
            "M2 24A10 10 0 0 0 22 24",
            "M20 2a10 10 0 0 1 0 20",
            "M12 2A10 2 0 0 1 12 22",
        ];
        for bad in drawn_outside {
            assert_eq!(path(bad), outside, "{bad}");
        }
        let drawn_inside = [
            "M2 24A10 10 0 0 1 22 24",
            "M0 12A12 12 0 0 1 24 12",
            "M20 2a10 10 0 0 0 0 20",
            "M2 12a1 1 0 0 1 20 0",
            "M2 2C2 2 4 20 12 12S23 2 22 22",
            "M2 2Q12 2 12 12T22 22",
            "M12 2A10 2 90 0 1 12 22",
        ];
        for good in drawn_inside {
            assert!(path(good).is_ok(), "{good}");
        }
        Ok(())
    }

    #[test]
    fn hostile_text_is_refused_with_a_typed_error_that_never_echoes_it() -> R {
        use Forbidden as F;
        let structural = [
            ("url(https://x.example/a.png)", F::Function),
            ("expression(alert(1))", F::Function),
            ("var(--primary)", F::Function),
            ("attr(title)", F::Function),
            ("0 0 url(#a)", F::Function),
            ("red;color:blue", F::Semicolon),
            ("1px}body{x", F::Brace),
            ("{color.primary}}", F::Brace),
            ("{color.primary", F::Brace),
            ("0/*x*/", F::Comment),
            ("\\31 px", F::Backslash),
            ("@import x", F::AtRule),
            ("1 !important", F::Bang),
            ("</style>", F::AngleBracket),
            ("'Mona'", F::Quote),
            ("a\u{0}b", F::Character),
            ("caf\u{e9}", F::Character),
        ];
        let huge = "a".repeat(1 << 20);
        for (name, numeric, parse) in PARSERS {
            for (input, expected) in structural {
                let refused = parse(input);
                assert_eq!(
                    refused,
                    Err(ValueError::Forbidden(expected)),
                    "{name}: {input}"
                );
            }
            assert!(
                matches!(parse(&huge), Err(ValueError::TooLong { .. })),
                "{name}"
            );
            // A font family may be named "Infinity" or "1e3"; every other value refuses them,
            // and a number names why.
            for input in ["NaN", "-inf", "Infinity", "1e3", "2E-4", "1.5e+2"] {
                let refused = parse(input);
                assert!(refused.is_err() || name == "font", "{name}: {input}");
                if numeric {
                    let why = if input.contains(['e', 'E']) {
                        ValueError::Exponent
                    } else {
                        ValueError::NotFinite
                    };
                    assert_eq!(refused, Err(why), "{name}: {input}");
                }
            }
        }
        assert_eq!(
            PathData::parse("M1e3 0", icon_box()?),
            Err(ValueError::Exponent)
        );
        assert_eq!(parse_number("99999999", WIDE), Err(MAGNITUDE));
        for (name, _, parse) in PARSERS {
            for input in structural
                .iter()
                .map(|(i, _)| *i)
                .chain(["url(javascript:alert(1))"])
            {
                if let Err(err) = parse(input) {
                    let shown = format!("{err} {err:?}");
                    assert!(
                        !shown.contains(input) && !shown.contains("javascript"),
                        "{name}: {shown}"
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn the_host_writes_no_construct_that_could_leave_a_value() -> R {
        let shadows = ShadowList::from_json(
            &json!([{ "x": 1, "blur": 4, "color": "{custom.glow} / 0.5", "inset": true }]),
        )?;
        let gradient = Gradient::from_json(
            &json!({ "kind": "conic", "at": [10, 90], "stops": [{ "color": "#123" }, { "color": "{color.ring}" }] }),
        )?;
        let written = [
            Color::parse("rgba(1, 2, 3, 0.4)")?.to_css(&vars)?,
            shadows.to_css(&vars)?,
            gradient.to_css(&vars)?,
            FontAxes::from_json(&json!({ "opsz": 14, "slnt": -6 }))?.to_css(),
            FontFamily::parse("Doto")?.to_css(),
            Easing::parse("steps(8)")?.to_string(),
            Length::parse("2", LengthUnit::Rem, WIDE)?.to_string(),
            Time::parse("80", WIDE)?.to_string(),
        ];
        for css in written {
            for bad in ["url(", "@", ";", "!", "<", "\\", "/*", "{", "}"] {
                assert!(!css.contains(bad), "{css}");
            }
        }
        Ok(())
    }
}
