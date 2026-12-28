//! Pure static checks and notice builder for a theme pack's optional raw CSS (D-104,
//! EPC-025 ENGINE-07, spec §4.6).
//!
//! As §4.6 notes, this static check is a courtesy layer behind the page's
//! Content-Security-Policy wall. It reads the stylesheet as CSS Syntax Module Level 3 tokens
//! with escapes resolved, and refuses:
//! - a file over the byte cap (`256 KiB` by default, or the contract's `raw_css_bytes`),
//! - any text matching the shared credential patterns (`definitions/secret-patterns.json`),
//! - any construct that takes an address: `url()`, `src()`, a string inside `image-set()` (and
//!   its vendor-prefixed forms) or `image()`, `@import`, `@font-face`, `@namespace`,
//! - anything not well formed: an unclosed or mismatched block (`{}`, `()`, `[]`), string, or
//!   comment.
//!
//! Pure: no I/O.

use flow_contracts::{
    Blake3Hash, ThemePackId, ThemePackRefusal, ThemeRawCssCause, ThemeRawCssNotice, ThemeSizeUnit,
};

use crate::extension_pack::pack_notice_hash;
use crate::flow_portability::collect_secret_pattern_hits;

/// Default maximum size of a pack's raw CSS stylesheet (256 KiB, spec §4.6 and §6.5).
pub const RAW_CSS_MAX_BYTES: u64 = 256 * 1024;

/// Domain separation tag for raw CSS consent notice hashes.
pub const RAW_CSS_NOTICE_HASH_DOMAIN: &[u8] = b"prometheon.theme-raw-css-notice.v1";

/// Summary produced for a raw CSS stylesheet that passed the static check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CheckedRawCss {
    /// Byte length of the stylesheet.
    pub bytes: u32,
    /// Number of block rules (`{ ... }`) in the stylesheet.
    pub rule_count: u32,
    /// Number of `!important` annotations (with CSS escapes and comments resolved).
    pub important_count: u32,
}

/// Checks a pack's raw CSS against the byte cap, the shared secret scan, and the CSS Syntax
/// Level 3 static checks of §4.6.
///
/// # Errors
/// - [`ThemePackRefusal::TooLarge`] when `css.len() > max_bytes`,
/// - [`ThemePackRefusal::SecretFound`] when `css` matches `definitions/secret-patterns.json`,
/// - [`ThemePackRefusal::RawCssInvalid`] with the 1-based line number and cause when `css`
///   holds an address-taking construct or is not well formed.
pub fn check_raw_css(
    location: &str,
    css: &str,
    max_bytes: u64,
) -> Result<CheckedRawCss, ThemePackRefusal> {
    let size = css.len() as u64;
    if size > max_bytes {
        return Err(ThemePackRefusal::TooLarge {
            path: location.to_owned(),
            size: u32::try_from(size).unwrap_or(u32::MAX),
            max: u32::try_from(max_bytes).unwrap_or(u32::MAX),
            unit: ThemeSizeUnit::Bytes,
        });
    }
    if let Some(pattern_id) = collect_secret_pattern_hits(css).into_iter().next() {
        return Err(ThemePackRefusal::SecretFound {
            location: location.to_owned(),
            pattern_id,
        });
    }
    let stats = scan_css(css)?;
    Ok(CheckedRawCss {
        bytes: u32::try_from(css.len()).unwrap_or(u32::MAX),
        rule_count: stats.rule_count,
        important_count: stats.important_count,
    })
}

/// Computes the BLAKE3 notice hash covering the pack's id, version, and raw CSS bytes.
/// A new version or changed stylesheet always produces a different hash so consent must be
/// confirmed again.
#[must_use]
pub fn raw_css_notice_hash(id: &ThemePackId, version: &str, css: &str) -> Blake3Hash {
    pack_notice_hash(
        RAW_CSS_NOTICE_HASH_DOMAIN,
        &[id.0.as_bytes(), version.as_bytes(), css.as_bytes()],
    )
}

/// Builds the [`ThemeRawCssNotice`] shown before a pack's raw CSS may be used.
#[must_use]
pub fn raw_css_notice(
    id: &ThemePackId,
    version: &str,
    css: &str,
    include_css: bool,
) -> ThemeRawCssNotice {
    ThemeRawCssNotice {
        bytes: u32::try_from(css.len()).unwrap_or(u32::MAX),
        notice_hash: raw_css_notice_hash(id, version, css),
        css: include_css.then(|| css.to_owned()),
    }
}

// ----- CSS Syntax Module Level 3 tokenizer and checker -----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ScanStats {
    rule_count: u32,
    important_count: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Delim {
    Brace,
    Bracket,
    Paren,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OpenBlock {
    delim: Delim,
    forbids_strings: bool,
    line: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Token {
    Whitespace,
    String {
        line: u32,
    },
    Ident {
        is_important: bool,
    },
    Open {
        delim: Delim,
        forbids_strings: bool,
        line: u32,
    },
    Close {
        delim: Delim,
        line: u32,
    },
    Bang,
    Other,
}

/// CSS Syntax Level 3 §3.2 & §3.3 input stream preprocessing:
/// - strips a single leading UTF-8 BOM,
/// - collapses `\r\n`, `\r`, and `\f` (U+000C) into `\n` (U+000A),
/// - replaces `\0` (U+0000) with U+FFFD.
fn preprocess(css: &str) -> Vec<char> {
    let trimmed = css.strip_prefix('\u{FEFF}').unwrap_or(css);
    let mut out = Vec::with_capacity(trimmed.len());
    let mut iter = trimmed.chars().peekable();
    while let Some(ch) = iter.next() {
        match ch {
            '\r' => {
                if iter.peek() == Some(&'\n') {
                    let _ = iter.next();
                }
                out.push('\n');
            }
            '\u{000C}' => out.push('\n'),
            '\0' => out.push('\u{FFFD}'),
            other => out.push(other),
        }
    }
    out
}

const fn is_ident_start(ch: char) -> bool {
    ch.is_ascii_alphabetic() || ch == '_' || ch >= '\u{0080}'
}

const fn is_ident_char(ch: char) -> bool {
    is_ident_start(ch) || ch.is_ascii_digit() || ch == '-'
}

const fn is_whitespace(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n')
}

const fn is_valid_escape_pair(c0: Option<char>, c1: Option<char>) -> bool {
    matches!(c0, Some('\\')) && !matches!(c1, Some('\n'))
}

fn is_forbidden_at_keyword(name: &str) -> bool {
    name.eq_ignore_ascii_case("import")
        || name.eq_ignore_ascii_case("font-face")
        || name.eq_ignore_ascii_case("namespace")
}

fn is_forbidden_function(name: &str) -> bool {
    name.eq_ignore_ascii_case("url") || name.eq_ignore_ascii_case("src")
}

fn forbids_string_args(name: &str) -> bool {
    name.eq_ignore_ascii_case("image-set")
        || name.eq_ignore_ascii_case("-webkit-image-set")
        || name.eq_ignore_ascii_case("-moz-image-set")
        || name.eq_ignore_ascii_case("-o-image-set")
        || name.eq_ignore_ascii_case("-ms-image-set")
        || name.eq_ignore_ascii_case("image")
}

const fn invalid(line: u32, cause: ThemeRawCssCause) -> ThemePackRefusal {
    ThemePackRefusal::RawCssInvalid { line, cause }
}

struct Tokenizer {
    chars: Vec<char>,
    pos: usize,
    line: u32,
}

impl Tokenizer {
    fn new(css: &str) -> Self {
        Self {
            chars: preprocess(css),
            pos: 0,
            line: 1,
        }
    }

    fn peek(&self, offset: usize) -> Option<char> {
        self.chars.get(self.pos.saturating_add(offset)).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.chars.get(self.pos).copied()?;
        self.pos += 1;
        if ch == '\n' {
            self.line = self.line.saturating_add(1);
        }
        Some(ch)
    }

    /// CSS Syntax Level 3 §4.3.9: check if three code points would start an ident sequence.
    fn would_start_ident(&self, offset: usize) -> bool {
        match self.peek(offset) {
            Some('-') => match self.peek(offset + 1) {
                Some(c1) if is_ident_start(c1) || c1 == '-' => true,
                c1 => is_valid_escape_pair(c1, self.peek(offset + 2)),
            },
            Some(c0) if is_ident_start(c0) => true,
            Some('\\') => is_valid_escape_pair(Some('\\'), self.peek(offset + 1)),
            Some(_) | None => false,
        }
    }

    /// CSS Syntax Level 3 §4.3.10: check if three code points would start a number.
    fn would_start_number(&self, offset: usize) -> bool {
        match self.peek(offset) {
            Some('+' | '-') => match self.peek(offset + 1) {
                Some(c1) if c1.is_ascii_digit() => true,
                Some('.') => self.peek(offset + 2).is_some_and(|c2| c2.is_ascii_digit()),
                Some(_) | None => false,
            },
            Some('.') => self.peek(offset + 1).is_some_and(|c1| c1.is_ascii_digit()),
            Some(c0) if c0.is_ascii_digit() => true,
            Some(_) | None => false,
        }
    }

    /// CSS Syntax Level 3 §4.3.2: consume comments (`/* ... */`). Unclosed comment is refused.
    fn skip_comments(&mut self) -> Result<(), ThemePackRefusal> {
        while self.peek(0) == Some('/') && self.peek(1) == Some('*') {
            let start_line = self.line;
            let _ = self.bump();
            let _ = self.bump();
            loop {
                match self.bump() {
                    None => return Err(invalid(start_line, ThemeRawCssCause::Malformed)),
                    Some('*') if self.peek(0) == Some('/') => {
                        let _ = self.bump();
                        break;
                    }
                    Some(_) => {}
                }
            }
        }
        Ok(())
    }

    /// CSS Syntax Level 3 §4.3.7: consume an escaped code point (after `\` has been consumed).
    fn consume_escaped(&mut self) -> char {
        match self.bump() {
            None => '\u{FFFD}',
            Some(c) if c.is_ascii_hexdigit() => {
                let mut value = c.to_digit(16).unwrap_or(0);
                for _ in 0..5 {
                    if let Some(next) = self.peek(0)
                        && next.is_ascii_hexdigit()
                    {
                        let _ = self.bump();
                        value = value * 16 + next.to_digit(16).unwrap_or(0);
                    } else {
                        break;
                    }
                }
                if self.peek(0).is_some_and(is_whitespace) {
                    let _ = self.bump();
                }
                if value == 0 || (0xD800..=0xDFFF).contains(&value) || value > 0x10_FFFF {
                    '\u{FFFD}'
                } else {
                    char::from_u32(value).unwrap_or('\u{FFFD}')
                }
            }
            Some(c) => c,
        }
    }

    /// CSS Syntax Level 3 §4.3.11: consume an ident sequence, resolving escapes.
    fn consume_ident_sequence(&mut self) -> String {
        let mut out = String::new();
        loop {
            match self.peek(0) {
                Some(c) if is_ident_char(c) => {
                    let _ = self.bump();
                    out.push(c);
                }
                Some('\\') if is_valid_escape_pair(Some('\\'), self.peek(1)) => {
                    let _ = self.bump();
                    out.push(self.consume_escaped());
                }
                Some(_) | None => break,
            }
        }
        out
    }

    /// CSS Syntax Level 3 §4.3.4: consume an ident-like token (`url()`, `function(`, or ident).
    fn consume_ident_like(&mut self) -> Result<Token, ThemePackRefusal> {
        let start_line = self.line;
        let name = self.consume_ident_sequence();
        if self.peek(0) == Some('(') {
            let _ = self.bump();
            if is_forbidden_function(&name) {
                return Err(invalid(start_line, ThemeRawCssCause::TakesAddress));
            }
            return Ok(Token::Open {
                delim: Delim::Paren,
                forbids_strings: forbids_string_args(&name),
                line: start_line,
            });
        }
        Ok(Token::Ident {
            is_important: name.eq_ignore_ascii_case("important"),
        })
    }

    /// CSS Syntax Level 3 §4.3.5: consume a string token (after opening quote was consumed).
    /// Unclosed strings (EOF or unescaped newline) are refused as malformed.
    fn consume_string(&mut self, quote: char, start_line: u32) -> Result<Token, ThemePackRefusal> {
        loop {
            match self.bump() {
                None | Some('\n') => {
                    return Err(invalid(start_line, ThemeRawCssCause::Malformed));
                }
                Some(c) if c == quote => return Ok(Token::String { line: start_line }),
                Some('\\') => match self.peek(0) {
                    None => return Err(invalid(start_line, ThemeRawCssCause::Malformed)),
                    Some('\n') => {
                        let _ = self.bump();
                    }
                    Some(_) => {
                        let _ = self.consume_escaped();
                    }
                },
                Some(_) => {}
            }
        }
    }

    /// CSS Syntax Level 3 §4.3.3 & §4.3.12: consume a numeric token (number, percentage, or
    /// dimension).
    fn consume_numeric(&mut self) {
        if matches!(self.peek(0), Some('+' | '-')) {
            let _ = self.bump();
        }
        while self.peek(0).is_some_and(|c| c.is_ascii_digit()) {
            let _ = self.bump();
        }
        if self.peek(0) == Some('.') && self.peek(1).is_some_and(|c| c.is_ascii_digit()) {
            let _ = self.bump();
            while self.peek(0).is_some_and(|c| c.is_ascii_digit()) {
                let _ = self.bump();
            }
        }
        if matches!(self.peek(0), Some('e' | 'E')) {
            let has_exp = match self.peek(1) {
                Some('+' | '-') => self.peek(2).is_some_and(|c| c.is_ascii_digit()),
                Some(c) => c.is_ascii_digit(),
                None => false,
            };
            if has_exp {
                let _ = self.bump();
                if matches!(self.peek(0), Some('+' | '-')) {
                    let _ = self.bump();
                }
                while self.peek(0).is_some_and(|c| c.is_ascii_digit()) {
                    let _ = self.bump();
                }
            }
        }
        if self.would_start_ident(0) {
            let _ = self.consume_ident_sequence();
        } else if self.peek(0) == Some('%') {
            let _ = self.bump();
        }
    }

    /// CSS Syntax Level 3 §4.3.1: consume the next token, or `None` at EOF.
    fn next_token(&mut self) -> Result<Option<Token>, ThemePackRefusal> {
        self.skip_comments()?;
        let Some(ch) = self.peek(0) else {
            return Ok(None);
        };
        let start_line = self.line;
        if is_whitespace(ch) {
            while self.peek(0).is_some_and(is_whitespace) {
                let _ = self.bump();
            }
            return Ok(Some(Token::Whitespace));
        }
        match ch {
            '"' | '\'' => {
                let _ = self.bump();
                self.consume_string(ch, start_line).map(Some)
            }
            '#' => {
                let _ = self.bump();
                if self.peek(0).is_some_and(is_ident_char)
                    || is_valid_escape_pair(self.peek(0), self.peek(1))
                {
                    let _ = self.consume_ident_sequence();
                }
                Ok(Some(Token::Other))
            }
            '(' | '[' | '{' => {
                let _ = self.bump();
                let delim = match ch {
                    '(' => Delim::Paren,
                    '[' => Delim::Bracket,
                    _ => Delim::Brace,
                };
                Ok(Some(Token::Open {
                    delim,
                    forbids_strings: false,
                    line: start_line,
                }))
            }
            ')' | ']' | '}' => {
                let _ = self.bump();
                let delim = match ch {
                    ')' => Delim::Paren,
                    ']' => Delim::Bracket,
                    _ => Delim::Brace,
                };
                Ok(Some(Token::Close {
                    delim,
                    line: start_line,
                }))
            }
            '!' => {
                let _ = self.bump();
                Ok(Some(Token::Bang))
            }
            '+' | '.' => {
                if self.would_start_number(0) {
                    self.consume_numeric();
                } else {
                    let _ = self.bump();
                }
                Ok(Some(Token::Other))
            }
            '-' => {
                if self.would_start_number(0) {
                    self.consume_numeric();
                    Ok(Some(Token::Other))
                } else if self.peek(1) == Some('-') && self.peek(2) == Some('>') {
                    let _ = self.bump();
                    let _ = self.bump();
                    let _ = self.bump();
                    Ok(Some(Token::Other))
                } else if self.would_start_ident(0) {
                    self.consume_ident_like().map(Some)
                } else {
                    let _ = self.bump();
                    Ok(Some(Token::Other))
                }
            }
            '<' => {
                if self.peek(1) == Some('!')
                    && self.peek(2) == Some('-')
                    && self.peek(3) == Some('-')
                {
                    let _ = self.bump();
                    let _ = self.bump();
                    let _ = self.bump();
                    let _ = self.bump();
                } else {
                    let _ = self.bump();
                }
                Ok(Some(Token::Other))
            }
            '@' => {
                let _ = self.bump();
                if self.would_start_ident(0) {
                    let name = self.consume_ident_sequence();
                    if is_forbidden_at_keyword(&name) {
                        return Err(invalid(start_line, ThemeRawCssCause::TakesAddress));
                    }
                }
                Ok(Some(Token::Other))
            }
            '\\' => {
                if is_valid_escape_pair(Some('\\'), self.peek(1)) {
                    self.consume_ident_like().map(Some)
                } else {
                    let _ = self.bump();
                    Ok(Some(Token::Other))
                }
            }
            c if c.is_ascii_digit() => {
                self.consume_numeric();
                Ok(Some(Token::Other))
            }
            c if is_ident_start(c) => self.consume_ident_like().map(Some),
            _ => {
                let _ = self.bump();
                Ok(Some(Token::Other))
            }
        }
    }
}

fn scan_css(css: &str) -> Result<ScanStats, ThemePackRefusal> {
    let mut tokenizer = Tokenizer::new(css);
    let mut stack: Vec<OpenBlock> = Vec::new();
    let mut forbid_string_depth: usize = 0;
    let mut rule_count: u32 = 0;
    let mut important_count: u32 = 0;
    let mut after_bang = false;

    while let Some(token) = tokenizer.next_token()? {
        match token {
            Token::Whitespace => {}
            Token::Bang => after_bang = true,
            Token::Ident { is_important } => {
                if after_bang && is_important {
                    important_count = important_count.saturating_add(1);
                }
                after_bang = false;
            }
            Token::String { line } => {
                after_bang = false;
                if forbid_string_depth > 0 {
                    return Err(invalid(line, ThemeRawCssCause::TakesAddress));
                }
            }
            Token::Open {
                delim,
                forbids_strings,
                line,
            } => {
                after_bang = false;
                if delim == Delim::Brace {
                    rule_count = rule_count.saturating_add(1);
                }
                if forbids_strings {
                    forbid_string_depth = forbid_string_depth.saturating_add(1);
                }
                stack.push(OpenBlock {
                    delim,
                    forbids_strings,
                    line,
                });
            }
            Token::Close { delim, line } => {
                after_bang = false;
                match stack.pop() {
                    Some(open) if open.delim == delim => {
                        if open.forbids_strings {
                            forbid_string_depth = forbid_string_depth.saturating_sub(1);
                        }
                    }
                    Some(_) | None => return Err(invalid(line, ThemeRawCssCause::Malformed)),
                }
            }
            Token::Other => after_bang = false,
        }
    }

    if let Some(unclosed) = stack.last() {
        return Err(invalid(unclosed.line, ThemeRawCssCause::Malformed));
    }

    Ok(ScanStats {
        rule_count,
        important_count,
    })
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::path::PathBuf;

    use flow_contracts::{THEME_MANIFEST_FILE, ThemePackTheme, ThemeRawCssReport};
    use serde_json::{Map, Value, json};

    use crate::theme_contract::ThemeContract;
    use crate::theme_pack::{ThemeCheckContext, ThemePackEntry, check_theme_pack};

    use super::*;

    type TestResult = Result<(), Box<dyn Error>>;
    type PackFiles = Vec<(String, Vec<u8>)>;

    const CONTRACT: &[u8] = include_bytes!("../../../definitions/theme-contract.json");
    const BASE_THEME: &[u8] = include_bytes!("../../../definitions/themes/base/theme.json");

    fn raw_hostile_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/themes/raw-hostile")
    }

    fn pass_css(css: &str) -> Result<CheckedRawCss, Box<dyn Error>> {
        check_raw_css("raw.css", css, RAW_CSS_MAX_BYTES)
            .map_err(|refusal| format!("refused: {refusal:?}").into())
    }

    fn valid_pack_with_raw_css(css_bytes: &[u8]) -> Result<PackFiles, Box<dyn Error>> {
        let valid_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/themes/hostile/_valid.json");
        let valid: Value = serde_json::from_slice(&std::fs::read(valid_path)?)?;
        let files = valid
            .get("files")
            .and_then(Value::as_object)
            .ok_or("missing files in _valid.json")?;
        let mut manifest = files
            .get(THEME_MANIFEST_FILE)
            .cloned()
            .ok_or("missing manifest")?;
        if let Some(obj) = manifest.as_object_mut() {
            obj.insert("raw_css".to_owned(), json!("raw.css"));
            obj.insert("touches".to_owned(), json!(["tokens", "raw_css"]));
        }
        let theme = files.get("theme.json").ok_or("missing theme.json")?;
        Ok(vec![
            (
                THEME_MANIFEST_FILE.to_owned(),
                serde_json::to_vec_pretty(&manifest)?,
            ),
            ("theme.json".to_owned(), serde_json::to_vec_pretty(theme)?),
            ("raw.css".to_owned(), css_bytes.to_vec()),
        ])
    }

    #[test]
    fn valid_css_passes_with_accurate_counts() -> TestResult {
        let css = r#"
            /* header comment with url(https://not-live.invalid) and @import "ignored"; */
            :root {
                --custom-url: "https://literal-text.invalid";
                --src: 1px;
            }
            @layer sub {
                [data-part="button"][data-variant='primary'] {
                    background-image: var(--asset-grid);
                    font-family: "asset-mono", monospace !important;
                    content: "hello \"quoted\" \\\nnext line";
                    border-width: calc(1px + 2px);
                }
            }
            .w-1\/2.text-\[13px\] {
                background: image-set(var(--asset-grid) 1x);
                color: image(oklch(0.6 0.1 200)) ! /* comment */ \69 mportant;
            }
        "#;
        let checked = pass_css(css)?;
        assert_eq!(checked.bytes, u32::try_from(css.len())?);
        assert_eq!(checked.rule_count, 4);
        assert_eq!(checked.important_count, 2);
        Ok(())
    }

    #[test]
    fn empty_and_whitespace_only_css_pass() -> TestResult {
        assert_eq!(
            pass_css("")?,
            CheckedRawCss {
                bytes: 0,
                rule_count: 0,
                important_count: 0,
            }
        );
        assert_eq!(
            pass_css("  \n\t/* ok */\r\n")?,
            CheckedRawCss {
                bytes: 14,
                rule_count: 0,
                important_count: 0,
            }
        );
        Ok(())
    }

    #[test]
    fn size_cap_enforced_at_exact_boundary() -> TestResult {
        let exact = " ".repeat(usize::try_from(RAW_CSS_MAX_BYTES)?);
        let ok = pass_css(&exact)?;
        assert_eq!(ok.bytes, u32::try_from(RAW_CSS_MAX_BYTES)?);

        let over = " ".repeat(usize::try_from(RAW_CSS_MAX_BYTES)? + 1);
        assert_eq!(
            check_raw_css("raw.css", &over, RAW_CSS_MAX_BYTES),
            Err(ThemePackRefusal::TooLarge {
                path: "raw.css".to_owned(),
                size: u32::try_from(RAW_CSS_MAX_BYTES)? + 1,
                max: u32::try_from(RAW_CSS_MAX_BYTES)?,
                unit: ThemeSizeUnit::Bytes,
            })
        );
        Ok(())
    }

    #[test]
    fn crlf_cr_ff_bom_and_nul_preprocessing_preserve_exact_line_numbers() {
        assert_eq!(
            check_raw_css(
                "raw.css",
                "\u{FEFF}.a {}\r\n.b {}\r.c {}\u{000C}.d { background: url(x); }",
                RAW_CSS_MAX_BYTES,
            ),
            Err(ThemePackRefusal::RawCssInvalid {
                line: 4,
                cause: ThemeRawCssCause::TakesAddress,
            })
        );
        // NUL replaced with U+FFFD per CSS Syntax §3.3; url(\0) is still refused.
        assert_eq!(
            check_raw_css(
                "raw.css",
                ".a {\n  background: url(\0);\n}",
                RAW_CSS_MAX_BYTES
            ),
            Err(ThemePackRefusal::RawCssInvalid {
                line: 2,
                cause: ThemeRawCssCause::TakesAddress,
            })
        );
        // Escaped newline continuation inside a string still increments the line counter.
        assert_eq!(
            check_raw_css(
                "raw.css",
                ".a { content: \"a\\\nb\"; }\n@import \"x\";",
                RAW_CSS_MAX_BYTES,
            ),
            Err(ThemePackRefusal::RawCssInvalid {
                line: 3,
                cause: ThemeRawCssCause::TakesAddress,
            })
        );
    }

    #[test]
    fn css_escape_rules_match_syntax_level_3() -> TestResult {
        // 6-digit max hex escape: 7th digit is NOT part of the escape.
        // `\000000` -> U+FFFD, followed by `75rl(` -> ident "\u{FFFD}75rl", NOT "url".
        assert!(check_raw_css("raw.css", ".a { x: \\00000075rl(a); }", RAW_CSS_MAX_BYTES).is_ok());

        // Single trailing whitespace after hex escape is consumed, joining the ident.
        assert_eq!(
            check_raw_css(
                "raw.css",
                ".a { background: \\75\trl(x); }",
                RAW_CSS_MAX_BYTES
            ),
            Err(ThemePackRefusal::RawCssInvalid {
                line: 1,
                cause: ThemeRawCssCause::TakesAddress,
            })
        );
        // Two spaces after hex escape leaves a space before `(`, so it is NOT a function token.
        assert!(
            check_raw_css(
                "raw.css",
                ".a { --x: \\75\\72\\6c  (x); }",
                RAW_CSS_MAX_BYTES
            )
            .is_ok()
        );

        // Escaped `(` is part of the ident, not a function opener.
        assert!(check_raw_css("raw.css", ".a { --x: url\\28 x\\29; }", RAW_CSS_MAX_BYTES).is_ok());

        // Backslash followed by newline outside a string is a delim, NOT a valid escape.
        assert!(check_raw_css("raw.css", ".a { --x: u\\\nrl(x); }", RAW_CSS_MAX_BYTES).is_ok());

        // Vendor-prefixed image-set variants with escapes and nested var() fallback strings.
        for bad in [
            ".a { background: -webkit-\\69 mage-set(\"x\" 1x); }",
            ".a { background: \\-webkit-image-set(\"x\" 1x); }",
            ".a { background: -moz-image-set('x' 1x); }",
            ".a { background: image(var(--x, \"y\")); }",
            ".a { background: IMAGE-SET(linear-gradient(red, blue) 1x, 'z' 2x); }",
            ".a { background: \\75\r\nrl(x); }",
            "@\\46 ONT-FACE { font-family: a; }",
            "@font\\-face { font-family: a; }",
            "@font\\2d face { font-family: a; }",
            "@\\49 MPORT \"a.css\";",
            "@\\4e AMESPACE \"a\";",
            ".a { background: \\53 RC(\"a\"); }",
        ] {
            assert_eq!(
                check_raw_css("raw.css", bad, RAW_CSS_MAX_BYTES),
                Err(ThemePackRefusal::RawCssInvalid {
                    line: 1,
                    cause: ThemeRawCssCause::TakesAddress,
                }),
                "expected TakesAddress for: {bad}"
            );
        }

        // Multi-line image-set reports the line of the offending string.
        assert_eq!(
            check_raw_css(
                "raw.css",
                ".a {\n  background: image-set(\n    \"https://evil.invalid/a.png\" 1x\n  );\n}",
                RAW_CSS_MAX_BYTES,
            ),
            Err(ThemePackRefusal::RawCssInvalid {
                line: 3,
                cause: ThemeRawCssCause::TakesAddress,
            })
        );

        // Non-address identifiers, brackets in strings/comments/escapes, and trailing backslash.
        for ok in [
            ".url { color: red; }",
            "[data-src=\"x\"] { content: \"url(x) @import { } [ ] ( )\"; }",
            "/* { ( [ */ .a\\7b b { --image-url: 1; background-image: linear-gradient(red, blue); }",
            ".a { color: #url; }",
            ".a { width: 10url; }",
            "<!-- .a { color: red; } -->",
            ".a { color: red; } \\",
        ] {
            pass_css(ok)?;
        }
        Ok(())
    }

    #[test]
    fn malformed_edge_cases_are_refused_with_line() {
        let cases: [(&str, u32); 11] = [
            (".a {\n  color: red;", 1),
            (".a {\n  width: calc(\n    10px\n}", 4),
            (".a[data-x\n{ color: red; }", 1),
            (".a { content: \"unclosed", 1),
            (".a {\n  content: 'line\nbreak';\n}", 2),
            (".a { content: \"trailing-escape\\", 1),
            (".a { content: \"escaped-quote\\\"", 1),
            ("/* ok */\n/* unclosed\nstill comment", 2),
            ("/*/", 1),
            (".a { color: red; }\n}", 2),
            (".a { width: 1px; ) }", 1),
        ];
        for (css, expected_line) in cases {
            assert_eq!(
                check_raw_css("raw.css", css, RAW_CSS_MAX_BYTES),
                Err(ThemePackRefusal::RawCssInvalid {
                    line: expected_line,
                    cause: ThemeRawCssCause::Malformed,
                }),
                "for css: {css:?}"
            );
        }
    }

    #[test]
    fn deep_nesting_is_iterative_and_never_overflows_stack() -> TestResult {
        let depth = 50_000;
        let mut css = String::with_capacity(depth * 2);
        for _ in 0..depth {
            css.push('(');
        }
        for _ in 0..depth {
            css.push(')');
        }
        pass_css(&css)?;
        Ok(())
    }

    #[test]
    fn notice_hash_is_deterministic_and_sensitive_to_id_version_and_css() {
        let id = ThemePackId::new("phosphor");
        let other_id = ThemePackId::new("phosphor2");
        let css = ".a { color: red; }\n";
        let n1 = raw_css_notice(&id, "1.0.0", css, true);
        let n2 = raw_css_notice(&id, "1.0.0", css, false);
        assert_eq!(n1.bytes, 19);
        assert_eq!(n1.notice_hash, n2.notice_hash);
        assert_eq!(n1.css.as_deref(), Some(css));
        assert_eq!(n2.css, None);

        // Changing id, version, or css changes the hash; boundary ambiguity cannot collide.
        assert_ne!(n1.notice_hash, raw_css_notice_hash(&other_id, "1.0.0", css));
        assert_ne!(n1.notice_hash, raw_css_notice_hash(&id, "1.0.1", css));
        assert_ne!(
            n1.notice_hash,
            raw_css_notice_hash(&id, "1.0.0", ".a { color: blue; }\n")
        );
        assert_ne!(
            raw_css_notice_hash(&ThemePackId::new("ab"), "c", "d"),
            raw_css_notice_hash(&ThemePackId::new("a"), "bc", "d")
        );
    }

    #[test]
    fn every_raw_hostile_fixture_matches_its_expectation_directly_and_in_pack_check() -> TestResult
    {
        let dir = raw_hostile_dir();
        let manifest_bytes = std::fs::read(dir.join("cases.json"))?;
        let cases_doc: Value = serde_json::from_slice(&manifest_bytes)?;
        let cases = cases_doc
            .get("cases")
            .and_then(Value::as_array)
            .ok_or("cases.json has no cases array")?;
        assert!(cases.len() >= 25, "expected at least 25 raw-hostile cases");

        // Every .css file in raw-hostile/ must be listed in cases.json.
        let mut css_files: Vec<String> = std::fs::read_dir(&dir)?
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".css"))
            .collect();
        css_files.sort();
        let mut listed: Vec<String> = cases
            .iter()
            .filter_map(|c| c.get("file").and_then(Value::as_str).map(str::to_owned))
            .collect();
        listed.sort();
        assert_eq!(
            css_files, listed,
            "every .css fixture must be in cases.json"
        );

        let contract = ThemeContract::from_slice(CONTRACT)?;
        let base: ThemePackTheme = serde_json::from_slice(BASE_THEME)?;
        let cx = ThemeCheckContext {
            contract: &contract,
            base: &base,
            core_version: "0.1.0",
            builtin: false,
            installed: false,
        };

        let mut refused_count = 0usize;
        let mut allowed_count = 0usize;
        for case in cases {
            let file = case
                .get("file")
                .and_then(Value::as_str)
                .ok_or("case missing file")?;
            let expect = case
                .get("expect")
                .and_then(Value::as_object)
                .ok_or("case missing expect")?;
            let status = expect
                .get("status")
                .and_then(Value::as_str)
                .ok_or("expect missing status")?;

            let bytes = std::fs::read(dir.join(file))?;
            let css = std::str::from_utf8(&bytes)?;
            let direct = check_raw_css("raw.css", css, RAW_CSS_MAX_BYTES);

            let pack_files = valid_pack_with_raw_css(&bytes)?;
            let entries: Vec<ThemePackEntry<'_>> = pack_files
                .iter()
                .map(|(path, content)| ThemePackEntry {
                    path,
                    bytes: content,
                    link: false,
                })
                .collect();
            let pack_result = check_theme_pack(&entries, &cx);

            match status {
                "refused" => {
                    refused_count += 1;
                    let direct_err = match direct {
                        Ok(_) => return Err(format!("{file}: direct check passed").into()),
                        Err(err) => err,
                    };
                    let pack_err = match pack_result {
                        Ok(_) => return Err(format!("{file}: pack check passed").into()),
                        Err(err) => err,
                    };
                    assert_eq!(direct_err, pack_err, "{file}: direct vs pack mismatch");
                    let got = serde_json::to_value(&direct_err)?;
                    for (key, want) in expect {
                        if key == "status" {
                            continue;
                        }
                        assert_eq!(
                            got.get(key),
                            Some(want),
                            "{file}: field {key} mismatch in {got}"
                        );
                    }
                }
                "allowed" => {
                    allowed_count += 1;
                    let summary = direct.map_err(|e| format!("{file}: direct refused {e:?}"))?;
                    let checked = pack_result.map_err(|e| format!("{file}: pack refused {e:?}"))?;
                    assert_eq!(
                        checked.report.raw_css,
                        Some(ThemeRawCssReport {
                            bytes: summary.bytes,
                            used: false,
                        }),
                        "{file}"
                    );
                }
                other => return Err(format!("{file}: unknown status {other}").into()),
            }
        }
        assert!(refused_count >= 25, "refused_count={refused_count}");
        assert!(allowed_count >= 5, "allowed_count={allowed_count}");
        Ok(())
    }

    #[test]
    fn pack_with_valid_raw_css_still_fails_normal_pack_checks_identically() -> TestResult {
        let contract = ThemeContract::from_slice(CONTRACT)?;
        let base: ThemePackTheme = serde_json::from_slice(BASE_THEME)?;
        let cx = ThemeCheckContext {
            contract: &contract,
            base: &base,
            core_version: "0.1.0",
            builtin: false,
            installed: false,
        };
        let valid_css = b".card { letter-spacing: 0.02em; }\n";
        let mut pack_files = valid_pack_with_raw_css(valid_css)?;
        // Corrupt theme.json with a low-contrast foreground so normal checks refuse it.
        if let Some((_, theme_bytes)) = pack_files.get_mut(1) {
            let mut map = Map::new();
            map.insert(
                "tokens".to_owned(),
                json!({ "light": { "color": { "foreground": "oklch(0.8 0 0)" } } }),
            );
            *theme_bytes = serde_json::to_vec(&Value::Object(map))?;
        }
        let entries: Vec<ThemePackEntry<'_>> = pack_files
            .iter()
            .map(|(path, content)| ThemePackEntry {
                path,
                bytes: content,
                link: false,
            })
            .collect();
        assert!(matches!(
            check_theme_pack(&entries, &cx),
            Err(ThemePackRefusal::LowContrast { .. })
        ));
        Ok(())
    }
}
