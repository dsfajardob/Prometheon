//! Masks key-shaped values before a run's text is stored, logged or sent on.
//!
//! [`mask_secrets`] replaces by [`SECRET_REMOVED_MARK`] what the export scan
//! ([`crate::collect_secret_pattern_hits`]) reports, with the same patterns and byte rules: a key
//! shape to the end of its word, the token after `Bearer`, a key variable's whole value (its name
//! and sign stay), and a private key block, one mark per line up to its END marker, the text's
//! end or `BLOCK_LIMIT`. It is [`MaskedStream`] over the whole text, so any cutting gives the same
//! bytes. A byte leaves once no tracker can still remove it; a value undecided for `HOLD_LIMIT`
//! bytes counts as a key. Patterns that do not load turn a text into the mark. Stricter than the
//! scan: a `-` outside a word or after a digit does not join the word after it (a removed line of
//! a diff, `--NAME=`, a context line of a search). The promise is that the scan finds nothing in
//! the output; a second pass may still change it once (a mark is longer than a short token, so a
//! mention of the marker near its 256-byte wait can go then). Not caught: a name and its value on
//! two lines of a diff; a `-` right after a colour code; a line break escaped twice; in a block,
//! a tab written as a code point escape or slashes escaped by a JSON writer.

use std::borrow::Cow;
use std::collections::VecDeque;

use crate::flow_portability::{
    LineMarker, MIN_BEARER_TOKEN_LEN, MIN_VARIABLE_VALUE_LEN, SecretCharset, SecretPatterns,
    is_bearer_byte, is_key_byte, is_secret_var_suffix, is_value_byte, matches_charset, patterns,
};

/// Stands where a removed value was: ASCII, no quote, no backslash, no line break.
pub const SECRET_REMOVED_MARK: &str = "[secret removed]";
const MARK_BYTES: &[u8] = SECRET_REMOVED_MARK.as_bytes();
const HOLD_LIMIT: usize = 4096;
/// How long a line with the BEGIN marker waits for the end text; a real header line is short.
const HEADER_LIMIT: usize = 256;
/// Where a block without END stops: a 16384-bit key is about 13 KiB.
const BLOCK_LIMIT: usize = 16 << 10;
/// What ends a key variable's value once it is a key: quotes, a backslash, separators.
const VALUE_ENDS: &[u8] = b"\"'`\\,;&|<>()[]{}";
const BEARER: &[u8] = b"Bearer";
/// How much of a long upper-case name is kept to test its ending.
const IDENT_TAIL: usize = 64;

/// Replaces each key-shaped value of `text` by [`SECRET_REMOVED_MARK`]; borrows when none (the
/// text is still copied once on the way).
#[must_use]
pub fn mask_secrets(text: &str) -> Cow<'_, str> {
    mask_with(Pats::default(), text)
}

fn mask_with(pats: Pats, text: &str) -> Cow<'_, str> {
    let mut stream = MaskedStream {
        pats,
        ..MaskedStream::default()
    };
    let mut out = stream.push(text.as_bytes());
    out.extend(stream.finish());
    if !stream.removed {
        return Cow::Borrowed(text);
    }
    Cow::Owned(String::from_utf8(out).unwrap_or_else(|_| SECRET_REMOVED_MARK.to_owned()))
}

/// The patterns as the scan reads them; `None` when they do not load or hold an empty word.
#[derive(Clone, Copy)]
struct Pats(Option<&'static SecretPatterns>);

impl Default for Pats {
    fn default() -> Self {
        Self(patterns().ok().filter(|p| usable(p)))
    }
}

fn usable(pats: &SecretPatterns) -> bool {
    let markers = pats.line_markers.iter().flat_map(|m| [&m.starts, &m.ends]);
    let shapes = pats.key_shapes.iter().map(|shape| &shape.prefix);
    let mut words = shapes.chain(&pats.key_variables).chain(markers);
    words.all(|word| !word.is_empty())
}

/// [`mask_secrets`] for a text that arrives in pieces: however it is cut, the pushes and the
/// finish give the bytes `mask_secrets` gives for the whole. No returned piece ends inside a
/// UTF-8 character or holds a byte of a removed value. At most `HOLD_LIMIT` bytes and the start
/// of one character are held back. Keep one stream per byte stream (stdout and stderr each), push
/// in arrival order and `finish` once at its end, also on a kill or a timeout, never on a timer:
/// a key cut there would pass. A masked line may no longer parse, so store it as raw text; the
/// output can be 8 times the input, so mask before cutting.
#[derive(Default)]
pub struct MaskedStream {
    pats: Pats,
    pos: usize,
    /// The scan's view of the next byte: not at a word start, after odd backslashes, the quote
    /// before it (escaped or not); and whether the byte before it is a digit.
    in_word: bool,
    odd: bool,
    quote: (Option<u8>, bool),
    digit: bool,
    cands: Vec<Cand>,
    pems: Vec<Pem>,
    /// Bytes a tracker may still remove, each with whether one did.
    window: VecDeque<(u8, bool)>,
    in_mark: bool,
    removed: bool,
    /// The start of a UTF-8 character the next piece completes.
    tail: Vec<u8>,
}

impl MaskedStream {
    /// Masks the next piece; gives out what is decided.
    pub fn push(&mut self, piece: &[u8]) -> Vec<u8> {
        let mut out = std::mem::take(&mut self.tail);
        let Pats(Some(pats)) = self.pats else {
            self.window.extend(piece.iter().map(|&byte| (byte, true)));
            self.emit(&mut out, self.window.len());
            return out;
        };
        self.pems.resize_with(pats.line_markers.len(), Pem::default);
        for &byte in piece {
            self.feed(pats, byte);
            let hold = self.hold().unwrap_or(self.pos);
            self.emit(&mut out, hold + self.window.len() - self.pos);
        }
        self.tail = out.split_off(out.len() - open_utf8_tail(&out));
        out
    }

    /// Ends the text and gives out what was held (an undecided value stays); then a new text.
    /// `take_removed` still answers for the text that ended.
    pub fn finish(&mut self) -> Vec<u8> {
        let mut out = std::mem::take(&mut self.tail);
        self.emit(&mut out, self.window.len());
        let done = std::mem::take(self);
        (self.pats, self.removed) = (done.pats, done.removed);
        out
    }

    /// Whether the next bytes can still change this group: bytes are held back, or the rest of a
    /// removed word or block is still to drop. False between `NAME=` and its value.
    #[must_use]
    pub fn is_holding(&self) -> bool {
        let dropping = |cand: &Cand| cand.run.as_ref().is_some_and(|run| run.hit);
        let held = !self.window.is_empty() || !self.tail.is_empty();
        held || self.cands.iter().any(dropping) || self.pems.iter().any(Pem::dropping)
    }

    /// Whether a mark was written since this was last asked.
    pub fn take_removed(&mut self) -> bool {
        std::mem::take(&mut self.removed)
    }

    fn feed(&mut self, pats: &'static SecretPatterns, byte: u8) {
        let pos = self.pos;
        self.window.push_back((byte, false));
        if !self.in_word {
            self.spawn(pats, pos, byte);
        }
        let base = pos + 1 - self.window.len();
        let (window, mut value_open) = (&mut self.window, false);
        self.cands.retain_mut(|cand| {
            let was_value = cand.in_value();
            let fed = cand.feed(pos, byte);
            // An older open value holds a newer one whole: the same run, longer.
            let held = cand.in_value() && !was_value && value_open;
            value_open |= cand.in_value();
            if let Fed::Drop(from) = fed {
                mark(window, base, from, pos);
            }
            !matches!(fed, Fed::Dead) && !held
        });
        for (pem, marker) in self.pems.iter_mut().zip(&pats.line_markers) {
            if let Some((from, to)) = pem.feed(marker, pos, byte) {
                mark(window, base, from, to);
            }
        }
        let (odd, quote) = (self.odd, matches!(byte, b'"' | b'\''));
        let joins = is_key_byte(byte) && (byte != b'-' || (self.in_word && !self.digit));
        self.in_word = joins && !(matches!(byte, b'n' | b'r' | b't') && odd);
        self.quote = (quote.then_some(byte), byte == b'"' && odd);
        self.digit = byte.is_ascii_digit();
        (self.odd, self.pos) = (byte == b'\\' && !odd, pos + 1);
    }

    /// Starts the trackers of the words that begin with this byte at a word start. (A prefix that
    /// began with b, f, n, r, t or u would see the letter of a JSON escape as a word start.)
    fn spawn(&mut self, pats: &'static SecretPatterns, pos: usize, byte: u8) {
        let shapes = pats.key_shapes.iter().map(|s| {
            let run = Run::new(pos, Class::Shape(s.charset), s.min_length, s.requires_digit);
            (s.prefix.as_bytes(), At::Word(0), At::Run, Some(run))
        });
        let names = pats.key_variables.iter().map(String::as_bytes);
        let names = names.map(|name| (name, At::Word(0), At::AfterName, None));
        let ident = byte.is_ascii_uppercase() || byte == b'_';
        let ident = ident.then_some((b"".as_slice(), At::Ident, At::AfterName, None));
        let bearer = [(BEARER, At::Word(0), At::Gap(false), None)];
        let words = shapes.chain(names).chain(bearer).chain(ident);
        for (word, at, then, run) in words.filter(|c| c.0.first().is_none_or(|&b| b == byte)) {
            let mut cand = Cand::default();
            (cand.word, cand.at, cand.then, cand.quote, cand.run) =
                (word, at, then, self.quote, run);
            self.cands.push(cand);
        }
    }

    fn hold(&self) -> Option<usize> {
        let cands = self.cands.iter().filter_map(|c| c.run.as_ref()?.hold());
        cands.chain(self.pems.iter().filter_map(Pem::hold)).min()
    }

    /// Writes the first `count` held bytes: a kept byte as it is, one mark per removed stretch.
    fn emit(&mut self, out: &mut Vec<u8>, count: usize) {
        for (byte, gone) in self.window.drain(..count) {
            if !gone {
                out.push(byte);
                self.in_mark = false;
            } else if !self.in_mark {
                out.extend_from_slice(MARK_BYTES);
                (self.in_mark, self.removed) = (true, true);
            }
        }
    }
}

/// Bytes at the end of `out` that open a UTF-8 character not yet complete.
fn open_utf8_tail(out: &[u8]) -> usize {
    let Some(back) = out.iter().rev().take(3).position(|b| b & 0xC0 != 0x80) else {
        return 0;
    };
    let need = match out[out.len() - 1 - back] {
        0xC2..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF4 => 4,
        _ => 0,
    };
    if back + 1 < need { back + 1 } else { 0 }
}

/// Marks the held bytes at positions `from..=to` as removed.
fn mark(window: &mut VecDeque<(u8, bool)>, base: usize, from: usize, to: usize) {
    let end = (to + 1).saturating_sub(base).min(window.len());
    let start = from.saturating_sub(base).min(end);
    window.range_mut(start..end).for_each(|slot| slot.1 = true);
}

/// A byte of a private key block besides its line breaks; any other ASCII byte ends the block,
/// so a JSON string's closing quote survives. Space, colon and comma are there for the header
/// lines of an old encrypted block (`Proc-Type: 4,ENCRYPTED`).
fn is_block_byte(byte: u8) -> bool {
    is_key_byte(byte) || byte >= 0x80 || b"+/= \t:,".contains(&byte)
}

/// What a tracker says of a byte: done, undecided, or the bytes from a position to it are gone.
enum Fed {
    Dead,
    Wait,
    Drop(usize),
}

/// Which bytes a run takes; a key shape, once a key, drops the rest of its word.
#[derive(Clone, Copy, Default)]
enum Class {
    Shape(SecretCharset),
    Bearer,
    #[default]
    Value,
}

/// A run that is a key at a length (and a digit) or after `HOLD_LIMIT` bytes undecided. A
/// Bearer token's "digit" is any sign the scan's `has_token_sign` reads: a digit, a mark of
/// `-._~+/` with a letter or digit after it (`punct`: the last byte was such a mark), or an `=`
/// right after a word long enough.
#[derive(Default)]
struct Run {
    start: usize,
    len: usize,
    min: usize,
    digit: bool,
    need_digit: bool,
    punct: bool,
    hit: bool,
    class: Class,
}

impl Run {
    fn new(start: usize, class: Class, min: usize, need_digit: bool) -> Self {
        let mut run = Self::default();
        (run.start, run.class, run.min, run.need_digit) = (start, class, min, need_digit);
        run
    }

    const fn decide(&mut self, pos: usize) -> Fed {
        let key = self.len >= self.min && (self.digit || !self.need_digit);
        let from = self.start;
        self.hit = key || pos + 1 - from >= HOLD_LIMIT;
        if self.hit { Fed::Drop(from) } else { Fed::Wait }
    }

    fn feed(&mut self, pos: usize, byte: u8) -> Fed {
        let takes = match self.class {
            Class::Shape(charset) if !self.hit => matches_charset(byte, charset),
            Class::Shape(_) => is_key_byte(byte),
            Class::Bearer => {
                is_bearer_byte(byte) || (byte == b'=' && (self.hit || self.len >= self.min))
            }
            Class::Value if self.hit => byte.is_ascii_graphic() && !VALUE_ENDS.contains(&byte),
            Class::Value => is_value_byte(byte),
        };
        if takes && !self.hit {
            let sign = match self.class {
                Class::Bearer => {
                    let after_mark = std::mem::replace(
                        &mut self.punct,
                        !byte.is_ascii_alphanumeric() && byte != b'=',
                    );
                    byte == b'=' || (after_mark && byte.is_ascii_alphanumeric())
                }
                Class::Shape(_) | Class::Value => false,
            };
            self.len += 1;
            self.digit = self.digit || sign || byte.is_ascii_digit();
            return self.decide(pos);
        }
        if takes { Fed::Drop(pos) } else { Fed::Dead }
    }

    fn hold(&self) -> Option<usize> {
        (!self.hit).then_some(self.start)
    }
}

/// Where a tracker stands; after a name it follows the scan's `has_secret_value_at`.
#[derive(Clone, Copy, Default)]
enum At {
    /// So many bytes of `word` matched.
    Word(usize),
    /// An upper-case name the scan treats as a key variable by its ending.
    Ident,
    AfterName,
    BeforeSep,
    /// (Second line, quote taken): spaces, one quote, then the value or (first line) a break.
    Pre(bool, bool),
    /// A backslash there: an escaped quote or line break.
    Bs(bool, bool),
    CrReal,
    EscCr,
    EscCrBs,
    Gap(bool),
    #[default]
    Run,
}

const LINE2: At = At::Pre(true, false);

/// A candidate that began at a word start: a key shape, `Bearer`, or a key variable's name.
#[derive(Default)]
struct Cand {
    word: &'static [u8],
    at: At,
    /// Where it goes once `word` is matched.
    then: At,
    quote: (Option<u8>, bool),
    ident: Vec<u8>,
    run: Option<Run>,
}

impl Cand {
    /// A key variable's value has begun (its name went to `AfterName` or `BeforeSep`).
    const fn in_value(&self) -> bool {
        matches!(self.then, At::AfterName | At::BeforeSep) && self.run.is_some()
    }

    fn feed(&mut self, pos: usize, byte: u8) -> Fed {
        loop {
            if let (At::Run, Some(run)) = (self.at, &mut self.run) {
                return run.feed(pos, byte);
            }
            let (next, used) = match self.at {
                At::Word(n) if self.word.get(n) != Some(&byte) => return Fed::Dead,
                At::Word(n) if n + 1 < self.word.len() => (At::Word(n + 1), true),
                At::Word(_) if matches!(self.then, At::Run) => {
                    self.at = At::Run;
                    return self.run.as_mut().map_or(Fed::Dead, |run| run.decide(pos));
                }
                At::Word(_) => (self.then, true),
                At::Ident if byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_' => {
                    self.ident.push(byte);
                    if self.ident.len() >= 2 * IDENT_TAIL {
                        self.ident.drain(..IDENT_TAIL);
                    }
                    (At::Ident, true)
                }
                At::Ident if std::str::from_utf8(&self.ident).is_ok_and(is_secret_var_suffix) => {
                    (At::AfterName, false)
                }
                At::AfterName if self.quote.1 && byte == b'\\' => {
                    // The closing quote is escaped: match it as a word.
                    (self.word, self.then) = (b"\\\"", At::BeforeSep);
                    (At::Word(1), true)
                }
                At::AfterName => (At::BeforeSep, self.quote.0 == Some(byte)),
                At::BeforeSep if matches!(byte, b'=' | b':') => (At::Pre(false, false), true),
                At::BeforeSep if matches!(byte, b' ' | b'\t') => (At::BeforeSep, true),
                At::Gap(_) if matches!(byte, b' ' | b'\t') => (At::Gap(true), true),
                At::Gap(true) if is_bearer_byte(byte) => {
                    self.run = Some(Run::new(pos, Class::Bearer, MIN_BEARER_TOKEN_LEN, true));
                    (At::Run, false)
                }
                At::Pre(..) if is_value_byte(byte) => {
                    self.run = Some(Run::new(pos, Class::Value, MIN_VARIABLE_VALUE_LEN, true));
                    (At::Run, false)
                }
                At::Pre(line2, quoted) => match byte {
                    b' ' | b'\t' => (self.at, true),
                    b'"' | b'\'' if !quoted => (At::Pre(line2, true), true),
                    b'\\' => (At::Bs(line2, quoted), true),
                    b'\n' if !line2 => (LINE2, true),
                    b'\r' if !line2 => (At::CrReal, true),
                    _ => return Fed::Dead,
                },
                At::Bs(line2, quoted) => match byte {
                    b'"' if !quoted => (At::Pre(line2, true), true),
                    b'n' if !line2 => (LINE2, true),
                    b'r' if !line2 => (At::EscCr, true),
                    _ => return Fed::Dead,
                },
                At::CrReal => (LINE2, byte == b'\n'),
                At::EscCr if byte == b'\\' => (At::EscCrBs, true),
                At::EscCr => (LINE2, false),
                At::EscCrBs if byte == b'n' => (LINE2, true),
                At::EscCrBs => (At::Bs(true, false), false),
                At::Ident | At::BeforeSep | At::Gap(_) | At::Run => return Fed::Dead,
            };
            self.at = next;
            if used {
                return Fed::Wait;
            }
        }
    }
}

/// Finds a needle anywhere, overlaps included; `open` holds where partial matches began.
fn find(open: &mut Vec<usize>, needle: &[u8], pos: usize, byte: u8) -> Option<usize> {
    open.push(pos);
    open.retain(|&s| needle.get(pos - s) == Some(&byte));
    // Only the oldest open match can be whole.
    let oldest = open.first().copied();
    let found = oldest.filter(|s| s + needle.len() == pos + 1);
    open.retain(|&s| s + needle.len() > pos + 1);
    found
}

#[derive(Default, Clone, Copy)]
enum Phase {
    #[default]
    Idle,
    /// The BEGIN marker began here; whether the last byte was a backslash.
    Header(usize, bool),
    /// In the block whose header began here; whether the last byte was a backslash.
    Block(usize, bool),
    /// The rest of the END marker's word.
    Extend,
}

/// A line marker: its header line, then its block.
#[derive(Default)]
struct Pem {
    begin: Vec<usize>,
    end: Vec<usize>,
    /// BEGIN markers seen while a header is open, oldest first: the next header if it gives up.
    later: VecDeque<usize>,
    phase: Phase,
}

impl Pem {
    /// The positions it removes with this byte.
    fn feed(&mut self, marker: &LineMarker, pos: usize, byte: u8) -> Option<(usize, usize)> {
        let end_found = find(&mut self.end, marker.ends.as_bytes(), pos, byte).is_some();
        let breaks = |bs| matches!(byte, b'\n' | b'\r') || (bs && matches!(byte, b'n' | b'r'));
        // Past its limit a block ends with its word; the text after it passes again.
        let over = byte & 0xC0 != 0x80
            && matches!(self.phase, Phase::Block(start, false) if pos >= start + BLOCK_LIMIT);
        let here = Some((pos, pos));
        let (phase, gone) = match if over { Phase::Extend } else { self.phase } {
            Phase::Header(_, bs) if breaks(bs) => (Phase::Idle, None),
            Phase::Header(start, _) if end_found => {
                (Phase::Block(start, false), Some((start, pos)))
            }
            // A line that only mentions the marker loses the marker alone; a later one takes over.
            Phase::Header(start, _) if pos + 1 - start >= HEADER_LIMIT => {
                let next = self.later.pop_front();
                let next = next.map_or(Phase::Idle, |next| Phase::Header(next, byte == b'\\'));
                (next, Some((start, start + marker.starts.len() - 1)))
            }
            Phase::Header(start, _) => (Phase::Header(start, byte == b'\\'), None),
            Phase::Block(start, bs) if breaks(bs) || (bs && byte == b't') => {
                (Phase::Block(start, false), None)
            }
            // A backslash stays; one more (a line break escaped twice) keeps the block open.
            Phase::Block(start, _) if byte == b'\\' => (Phase::Block(start, true), None),
            Phase::Block(_, false) if end_found => (Phase::Extend, here),
            Phase::Block(start, false) if is_block_byte(byte) => (Phase::Block(start, false), here),
            Phase::Extend if is_key_byte(byte) => (Phase::Extend, here),
            Phase::Idle | Phase::Block(..) | Phase::Extend => (Phase::Idle, None),
        };
        if !matches!(phase, Phase::Header(..)) {
            self.later.clear();
        }
        self.phase = phase;
        // A header still open keeps a new BEGIN marker for later; a block starts again at it.
        if let Some(start) = find(&mut self.begin, marker.starts.as_bytes(), pos, byte) {
            match self.phase {
                Phase::Header(..) => self.later.push_back(start),
                Phase::Idle | Phase::Block(..) | Phase::Extend => {
                    (self.phase, self.end) = (Phase::Header(start, false), Vec::new());
                }
            }
        }
        gone
    }

    /// A partial BEGIN match is younger than a whole one.
    fn hold(&self) -> Option<usize> {
        let Phase::Header(start, _) = self.phase else {
            return self.begin.first().copied();
        };
        Some(start)
    }

    const fn dropping(&self) -> bool {
        matches!(self.phase, Phase::Block(..) | Phase::Extend)
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::flow_portability::{KeyShape, collect_secret_pattern_hits};

    const CASES_JSON: &str = include_str!("../../../tests/fixtures/secret-scan-cases.json");
    const MARK: &str = SECRET_REMOVED_MARK;
    const FIVE_SECONDS: Duration = Duration::from_secs(5);
    const MEGABYTE: usize = 1 << 20;
    const LOWER: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    const UPPER: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    const BASE64: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    const PROSE: &str = "Commit 3f9a2c1 changed src/main.rs (+12 -3); 48 tests passed in 1.2s.\n";

    fn pats() -> &'static SecretPatterns {
        let Ok(pats) = patterns() else {
            panic!("the patterns file loads")
        };
        pats
    }

    fn first_shape() -> &'static KeyShape {
        let Some(shape) = pats().key_shapes.first() else {
            panic!("the patterns file has a key shape")
        };
        shape
    }

    fn marker() -> &'static LineMarker {
        let Some(marker) = pats().line_markers.first() else {
            panic!("the patterns file has a line marker")
        };
        marker
    }

    /// Builds every key at run time, from the prefixes and names of the patterns file.
    struct Gen(u64);

    impl Gen {
        fn below(&mut self, n: usize) -> usize {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 33) as usize % n.max(1)
        }

        fn text(&mut self, set: &[u8], len: usize) -> String {
            (0..len)
                .map(|_| char::from(set[self.below(set.len())]))
                .collect()
        }

        /// `len` bytes of `set`, a digit first.
        fn value(&mut self, set: &[u8], len: usize) -> String {
            format!("7{}", self.text(set, len - 1))
        }
    }

    fn shape_key(g: &mut Gen, shape: &KeyShape) -> String {
        let set = match shape.charset {
            SecretCharset::Key => LOWER,
            SecretCharset::UpperAlnum => UPPER,
        };
        format!("{}{}", shape.prefix, g.value(set, shape.min_length + 4))
    }

    /// A private key block: its lines joined by `nl`, and how many lines it has.
    fn pem(g: &mut Gen, nl: &str, body: usize, width: usize, end: bool) -> (String, usize) {
        let m = marker();
        let mut lines = vec![format!("{}RSA {}", m.starts, m.ends)];
        lines.extend((0..body).map(|_| g.text(BASE64, width)));
        if end {
            lines.push(format!("-----END RSA {}", m.ends));
        }
        let count = lines.len();
        (lines.join(nl), count)
    }

    fn marks(count: usize, nl: &str) -> String {
        vec![MARK; count].join(nl)
    }

    /// Masks `text`; the scan finds nothing afterwards and masking again changes nothing.
    fn checked(text: &str) -> String {
        let masked = mask_secrets(text).into_owned();
        let hits = collect_secret_pattern_hits(&masked);
        assert!(hits.is_empty(), "{hits:?} in {masked:?} from {text:?}");
        assert_eq!(mask_secrets(&masked), masked.as_str(), "masked twice");
        masked
    }

    /// What makes the scan report a hit: 0 nothing, 1 the text, else the rule of the first `-`
    /// after which the mask starts a word that the scan does not (2 a `-` outside a word, 3 a `-`
    /// after a digit) and the scan hits the rest read as a text of its own. Never asks the mask.
    fn hit(text: &str) -> u8 {
        let bytes = text.as_bytes();
        let hits = |t: &[u8]| !collect_secret_pattern_hits(&String::from_utf8_lossy(t)).is_empty();
        if hits(bytes) {
            return 1;
        }
        let (mut in_word, mut odd) = (false, false);
        for (i, &byte) in bytes.iter().enumerate() {
            let after_digit = i > 0 && bytes[i - 1].is_ascii_digit();
            let rule = match byte {
                b'-' if !in_word => 2,
                b'-' if after_digit => 3,
                _ => 0,
            };
            if rule > 0 && hits(&bytes[i + 1..]) {
                return rule;
            }
            in_word =
                rule == 0 && is_key_byte(byte) && !(matches!(byte, b'n' | b'r' | b't') && odd);
            odd = byte == b'\\' && !odd;
        }
        0
    }

    fn stream(pieces: &[&[u8]]) -> (Vec<u8>, Vec<Vec<u8>>) {
        let mut s = MaskedStream::default();
        let mut outs: Vec<Vec<u8>> = pieces.iter().map(|piece| s.push(piece)).collect();
        outs.push(s.finish());
        (outs.concat(), outs)
    }

    fn leaks(piece: &[u8], key: &str) -> bool {
        key.as_bytes()
            .windows(8)
            .any(|eight| piece.windows(8).any(|w| w == eight))
    }

    fn timed(text: &str) -> Cow<'_, str> {
        let started = Instant::now();
        let masked = mask_secrets(text);
        assert!(started.elapsed() < FIVE_SECONDS, "{:?}", started.elapsed());
        masked
    }

    #[test]
    fn masks_shapes_the_bearer_token_and_the_values_of_key_variables() {
        let mut g = Gen(1);
        for shape in &pats().key_shapes {
            let key = shape_key(&mut g, shape);
            assert_eq!(
                checked(&format!("use {key} now")),
                format!("use {MARK} now")
            );
        }
        let token = format!("{}.{}", g.value(LOWER, 20), g.text(LOWER, 12));
        assert_eq!(
            checked(&format!("Authorization: Bearer {token}\n")),
            format!("Authorization: Bearer {MARK}\n")
        );
        let names = pats().key_variables.iter().map(String::as_str);
        for name in names.chain(["DEPLOY_TOKEN", "SERVICE_PASS"]) {
            let value = g.value(LOWER, 24);
            for (text, want) in [
                (format!("{name}={value}"), format!("{name}={MARK}")),
                (
                    format!("export {name}=\"{value}\";"),
                    format!("export {name}=\"{MARK}\";"),
                ),
                (
                    format!("{name}:\n  '{value}'"),
                    format!("{name}:\n  '{MARK}'"),
                ),
            ] {
                assert_eq!(checked(&text), want);
            }
        }
    }

    /// A word after `Bearer` is a token only when it looks like one (a digit, an inner mark of
    /// `-._~+/`, or `=` after it): the sentence stays whole, however it is cut; a token goes.
    #[test]
    fn a_bearer_token_needs_a_sign_so_a_sentence_stays_whole() {
        const LETTERS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
        for text in [
            "Add Bearer authentication to the API",
            "We use Bearer authentication.",
            "Bearer authentication... or Bearer authorization-)",
            "{\"title\":\"Add Bearer authentication to the API\"}",
        ] {
            assert_eq!(checked(text), text);
            assert!(collect_secret_pattern_hits(text).is_empty(), "{text}");
            let bytes = text.as_bytes();
            for i in 0..=bytes.len() {
                assert_eq!(stream(&[&bytes[..i], &bytes[i..]]).0, bytes, "cut at {i}");
            }
        }
        let mut g = Gen(9);
        let digit = format!("{}{}", g.text(LETTERS, 16), g.value(LOWER, 4));
        let dotted = format!("{}.{}", g.text(LETTERS, 10), g.text(LETTERS, 10));
        let padded = format!("{}==", g.text(LETTERS, 16));
        for token in [&digit, &dotted, &padded] {
            assert_eq!(
                checked(&format!("Use Bearer {token} for it.")),
                format!("Use Bearer {MARK} for it.")
            );
        }
        // Too short for a token, even with a sign.
        let short = format!("Bearer {}=", g.text(LETTERS, 11));
        assert_eq!(checked(&short), short);
        // The mask and the scan agree on words and signs put together at random.
        let atoms = [
            "Bearer ",
            "authentication",
            "abcdef",
            ".",
            "-",
            "/",
            "=",
            "7",
            " ",
            "\n",
        ];
        for _ in 0..3000 {
            let text: String = (0..=g.below(10))
                .map(|_| atoms[g.below(atoms.len())])
                .collect();
            let masked = checked(&text);
            assert_eq!(masked != text, hit(&text) > 0, "{text:?} -> {masked:?}");
            let bytes = text.as_bytes();
            let i = g.below(bytes.len() + 1);
            assert_eq!(stream(&[&bytes[..i], &bytes[i..]]).0, masked.as_bytes());
        }
    }

    #[test]
    fn a_private_key_block_becomes_one_mark_per_line() {
        let mut g = Gen(2);
        for nl in ["\n", "\r\n"] {
            let (block, lines) = pem(&mut g, nl, 3, 64, true);
            assert_eq!(
                checked(&format!("key:{nl}{block}{nl}done")),
                format!("key:{nl}{}{nl}done", marks(lines, nl))
            );
            let (open, lines) = pem(&mut g, nl, 2, 64, false);
            assert_eq!(
                checked(&format!("key: {open}{nl}")),
                format!("key: {}{nl}", marks(lines, nl))
            );
        }
        // The escaped line breaks of a serialized JSON string; the object still parses.
        for end in [true, false] {
            let (block, lines) = pem(&mut g, "\n", 3, 64, end);
            let json = serde_json::json!({ "file": block, "next": "kept" }).to_string();
            let masked = checked(&json);
            let Ok(back) = serde_json::from_str::<serde_json::Value>(&masked) else {
                panic!("{masked}")
            };
            assert_eq!(back["file"], marks(lines, "\n"));
            assert_eq!(back["next"], "kept");
        }
    }

    #[test]
    fn the_mask_changes_a_text_exactly_when_the_scan_reports_a_hit() {
        let Ok(cases) = serde_json::from_str::<Vec<serde_json::Value>>(CASES_JSON) else {
            panic!("the shared cases parse")
        };
        let mut texts: Vec<String> = cases
            .iter()
            .filter_map(|case| case["text"].as_str().map(str::to_owned))
            .collect();
        assert!(texts.len() == cases.len() && texts.len() >= 60);
        let mut g = Gen(3);
        for (shape, name) in pats()
            .key_shapes
            .iter()
            .zip(pats().key_variables.iter().cycle())
        {
            let key = shape_key(&mut g, shape);
            let value = g.value(LOWER, 18);
            texts.push(key.clone());
            texts.push(format!("x_{key} {name}={} sk", g.text(LOWER, 15)));
            let doc = serde_json::json!({
                "log": format!("line\n{key}\n"),
                "env": format!("{name}=\"{value}\""),
                "note": format!("Bearer {}", g.value(LOWER, 30)),
            });
            texts.push(doc.to_string());
        }
        texts.push("Bearer authentication is used here".to_owned());
        for text in &texts {
            let masked = checked(text);
            assert_eq!(masked != *text, hit(text) > 0, "{text:?} -> {masked:?}");
            if text.starts_with('{') {
                assert!(serde_json::from_str::<serde_json::Value>(&masked).is_ok());
            }
        }
    }

    #[test]
    fn random_texts_keep_the_mask_and_the_scan_in_step() {
        let mut g = Gen(8);
        let (p, m) = (pats(), marker());
        let mut atoms: Vec<String> = [
            " ",
            "  ",
            "\t",
            "\n",
            "\r\n",
            "\r",
            "\\n",
            "\\r",
            "\\",
            "\\\\",
            "\"",
            "\\\"",
            "'",
            "=",
            ": ",
            ":",
            "-",
            "_",
            "/",
            "+",
            ".",
            "{",
            "}",
            ",",
            "$",
            "Bearer",
            "Bearer ",
            "TOKEN",
            "_KEY",
            "X_SECRET",
            "a1",
            "7",
            "zz",
            "Q",
            "é",
            "日",
            "-----END RSA ",
            // A hyphen that begins a word: a removed diff line, an option, a JSON string.
            "\n-",
            " --",
            "\"-",
            // A hyphen after a digit: the context lines of a search.
            "\n12-",
            "a/.env-3-",
            MARK,
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        atoms.extend(p.key_shapes.iter().map(|shape| shape.prefix.clone()));
        atoms.extend(p.key_variables.iter().cloned());
        atoms.extend([m.starts.clone(), m.ends.clone()]);
        for shape in &p.key_shapes {
            atoms.push(shape_key(&mut g, shape));
        }
        atoms.extend([g.value(LOWER, 16), g.text(LOWER, 14), g.value(UPPER, 18)]);
        let name = &p.key_variables[0];
        let (one, two) = (g.value(LOWER, 18), g.value(LOWER, 18));
        atoms.extend([
            format!("{name}={one}"),
            format!("DEPLOY_TOKEN=\n  \"{two}\""),
            g.text(BASE64, 20),
        ]);
        let mut by_rule = [0; 4];
        for round in 0..4000 {
            let count = 1 + g.below(24);
            let mut parts: Vec<String> = (0..count)
                .map(|_| atoms[g.below(atoms.len())].clone())
                .collect();
            // One text in ten holds a block over line breaks: plain, escaped once, escaped twice.
            let mut rows = Vec::new();
            if round % 10 == 0 {
                let nl = ["\n", "\\n", "\\\\n"][round / 10 % 3];
                let (block, _) = pem(&mut g, nl, 2, 16, round / 30 % 2 == 0);
                rows.extend(block.split(nl).skip(1).take(2).map(str::to_owned));
                parts.insert(g.below(parts.len() + 1), block);
            }
            let text = parts.concat();
            let masked = checked(&text);
            let kind = hit(&text);
            assert_eq!(masked != text, kind > 0, "{text:?} -> {masked:?}");
            by_rule[usize::from(kind)] += 1;
            assert!(
                !rows.iter().any(|row| leaks(masked.as_bytes(), row)),
                "{masked:?}"
            );
            let bytes = text.as_bytes();
            let i = g.below(bytes.len() + 1);
            let j = i + g.below(bytes.len() - i + 1);
            let (all, _) = stream(&[&bytes[..i], &bytes[i..j], &bytes[j..]]);
            assert_eq!(all, masked.as_bytes(), "{text:?} cut at {i}, {j}");
        }
        assert!(
            by_rule[2] >= 100 && by_rule[3] >= 50,
            "{by_rule:?} texts by the hyphen rules"
        );
    }

    #[test]
    fn every_cut_into_two_or_three_pieces_gives_the_whole_mask_and_no_key_bytes() {
        let mut g = Gen(4);
        let Some(name) = pats().key_variables.first() else {
            panic!("the patterns file names a key variable")
        };
        let key = shape_key(&mut g, first_shape());
        let value = g.value(LOWER, 20);
        let token = g.value(LOWER, 16);
        let (block, _) = pem(&mut g, "\\n", 1, 24, true);
        let Some(body) = block.split("\\n").nth(1).map(str::to_owned) else {
            panic!("the block has a body line")
        };
        let dotted = format!(
            "{}.{}.{}",
            g.value(LOWER, 18),
            g.text(LOWER, 10),
            g.text(LOWER, 10)
        );
        for (text, secret) in [
            (format!("a {key} b"), key),
            (format!("{name}=\"{value}\"\n"), value),
            (format!("x Bearer {token} y"), token),
            (format!("{{\"k\":\"{block}\"}}"), body),
            (format!("{name}={dotted} z"), dotted),
        ] {
            let whole = mask_secrets(&text).into_owned();
            assert_ne!(whole, text);
            let bytes = text.as_bytes();
            for i in 0..=bytes.len() {
                for j in i..=bytes.len() {
                    let (all, outs) = stream(&[&bytes[..i], &bytes[i..j], &bytes[j..]]);
                    assert_eq!(all, whole.as_bytes(), "{text:?} cut at {i}, {j}");
                    assert!(!outs.iter().any(|out| leaks(out, &secret)), "{i}, {j}");
                }
            }
        }
    }

    #[test]
    fn the_stream_says_whether_it_holds_and_whether_it_removed() {
        let mut g = Gen(5);
        let key = shape_key(&mut g, first_shape());
        let (head, rest) = key.split_at(6);
        let mut s = MaskedStream::default();
        assert_eq!(s.push(b"plain "), b"plain ");
        assert!(!s.is_holding() && !s.take_removed());
        assert!(s.push(head.as_bytes()).is_empty());
        assert!(s.is_holding() && !s.take_removed());
        assert_eq!(s.push(rest.as_bytes()), MARK.as_bytes());
        assert!(s.is_holding(), "the rest of the word is still to drop");
        assert!(s.take_removed() && !s.take_removed());
        assert_eq!(s.push(b" end"), b" end");
        assert!(!s.is_holding() && !s.take_removed());
        let spaced = format!(" {key}");
        assert_eq!(s.push(spaced.as_bytes()), format!(" {MARK}").as_bytes());
        assert!(
            s.finish().is_empty() && s.take_removed(),
            "it answers for the ended text"
        );
        assert!(s.finish().is_empty() && !s.take_removed());
        assert_eq!(s.push(b"fresh"), b"fresh");
    }

    #[test]
    fn a_block_escaped_twice_or_after_a_second_header_keeps_no_body_line() {
        let mut g = Gen(9);
        let (block, lines) = pem(&mut g, "\n", 3, 64, true);
        let body: Vec<&str> = block.lines().skip(1).take(3).collect();
        let clean = |masked: &str| body.iter().all(|row| !leaks(masked.as_bytes(), row));
        // A key file (one JSON string) inside a CLI's JSON stream line: each break is `\\n`.
        let file = serde_json::json!({ "private_key": block }).to_string();
        let line = serde_json::json!({ "type": "tool_result", "content": file }).to_string();
        let masked = checked(&line);
        assert!(clean(&masked), "{masked}");
        let Ok(outer) = serde_json::from_str::<serde_json::Value>(&masked) else {
            panic!("{masked}")
        };
        let inner = outer["content"]
            .as_str()
            .map(serde_json::from_str::<serde_json::Value>);
        let Some(Ok(inner)) = inner else {
            panic!("{masked}")
        };
        assert_eq!(inner["private_key"], marks(lines, "\n"));
        // A sentence that names a header line, or a block cut before its END, then a block.
        let (cut, _) = pem(&mut g, "\n", 1, 64, false);
        let Some(header) = block.lines().next() else {
            panic!("the block has a header line")
        };
        for before in [format!("It begins with {header}:\n"), format!("{cut}\n")] {
            let masked = checked(&format!("{before}{block}\nafter"));
            assert!(clean(&masked) && masked.ends_with("\nafter"), "{masked}");
        }
    }

    #[test]
    fn a_key_variable_loses_its_whole_value() {
        let mut g = Gen(10);
        let (head, tail) = (g.value(LOWER, 18), g.text(LOWER, 14));
        for sign in ".~:%@!$*#^?".chars() {
            let text = format!("DEPLOY_TOKEN={head}{sign}{tail} next");
            assert_eq!(
                checked(&text),
                format!("DEPLOY_TOKEN={MARK} next"),
                "{sign}"
            );
        }
        // It still stops where a shell or JSON needs it to.
        for end in [",", ";", "&", "|", ")", "]", "}", "\\", "'", " ", "\t"] {
            let text = format!("DEPLOY_TOKEN={head}{end}{tail}");
            assert_eq!(
                checked(&text),
                format!("DEPLOY_TOKEN={MARK}{end}{tail}"),
                "{end}"
            );
        }
        // A signed token of three parts: plain, inside a JSON string and after `Bearer`.
        let token = format!("{head}.{}.{}", g.text(LOWER, 40), g.text(LOWER, 30));
        let plain = format!("DEPLOY_TOKEN={token}\n");
        assert_eq!(checked(&plain), format!("DEPLOY_TOKEN={MARK}\n"));
        let json =
            |env: &str| serde_json::json!({ "env": format!("DEPLOY_TOKEN={env}") }).to_string();
        assert_eq!(checked(&json(&token)), json(MARK));
        assert_eq!(
            checked(&format!("Bearer {token}== x")),
            format!("Bearer {MARK} x")
        );
    }

    #[test]
    fn a_mention_of_the_marker_loses_the_marker_alone_and_a_block_without_end_stops() {
        let m = marker();
        // A search command's JSON line: the BEGIN marker, no key, no line break, over 6 KiB.
        let hits: Vec<u32> = (0..1500).collect();
        let cmd = format!("grep -rn '{}' .", m.starts);
        let line = serde_json::json!({ "cmd": cmd, "hits": hits }).to_string();
        assert!(line.len() > 6 << 10);
        let masked = checked(&line);
        assert_eq!(masked, line.replacen(&m.starts, MARK, 1));
        assert!(serde_json::from_str::<serde_json::Value>(&masked).is_ok());
        // A block without END stops after `BLOCK_LIMIT` bytes; the lines after it pass again.
        let (block, lines) = pem(&mut Gen(11), "\n", 300, 64, false);
        assert!(block.len() > BLOCK_LIMIT + 2000);
        let masked = checked(&block);
        let Some(last) = block.lines().last() else {
            panic!("the block has lines")
        };
        assert!(masked.starts_with(MARK) && masked.ends_with(last));
        assert!(masked.matches(MARK).count() < lines);
    }

    #[test]
    fn a_hyphen_outside_a_word_does_not_hide_the_word_after_it() {
        let mut g = Gen(12);
        let (key, value) = (shape_key(&mut g, first_shape()), g.value(LOWER, 20));
        let diff =
            format!("@@ -1 +1 @@\n-DEPLOY_TOKEN={value}\n+DEPLOY_TOKEN={value}\n-{key}\n+{key}\n");
        let want =
            format!("@@ -1 +1 @@\n-DEPLOY_TOKEN={MARK}\n+DEPLOY_TOKEN={MARK}\n-{MARK}\n+{MARK}\n");
        assert_eq!(checked(&diff), want);
        // Also after an escaped line break, inside a JSON string.
        let json = |text: &str| serde_json::json!({ "diff": text }).to_string();
        assert_eq!(checked(&json(&diff)), json(&want));
        // Nor at the start of a JSON string (a patch as lines), indented, or after a hyphen.
        let lines = |v: &str, k: &str| {
            serde_json::json!([format!("-DEPLOY_TOKEN={v}"), format!("-{k}")]).to_string()
        };
        assert_eq!(checked(&lines(&value, &key)), lines(MARK, MARK));
        let indented = format!("  -DEPLOY_TOKEN={value}\n  -{key}\n");
        assert_eq!(
            checked(&indented),
            format!("  -DEPLOY_TOKEN={MARK}\n  -{MARK}\n")
        );
        let options = format!("run --DEPLOY_TOKEN={value} --{key}");
        assert_eq!(
            checked(&options),
            format!("run --DEPLOY_TOKEN={MARK} --{MARK}")
        );
        // Inside a word a hyphen still joins it, as in the scan; an ordinary option loses nothing.
        let joined = format!("my-DEPLOY_TOKEN={value} x-{key} run --model=x --effort=high -v");
        assert!(collect_secret_pattern_hits(&joined).is_empty());
        assert_eq!(mask_secrets(&joined), joined.as_str());
    }

    #[test]
    fn a_hyphen_after_a_digit_does_not_hide_the_word_after_it() {
        let mut g = Gen(16);
        let (key, value) = (shape_key(&mut g, first_shape()), g.value(LOWER, 20));
        // The context lines of a search: number, hyphen, line; or file, hyphen, number, hyphen.
        for (text, want) in [
            (
                format!("12-DEPLOY_TOKEN={value}\n"),
                format!("12-DEPLOY_TOKEN={MARK}\n"),
            ),
            (
                format!("path/to/.env-12-DEPLOY_TOKEN={value}"),
                format!("path/to/.env-12-DEPLOY_TOKEN={MARK}"),
            ),
            (format!("file-12-{key} x"), format!("file-12-{MARK} x")),
        ] {
            assert_eq!(checked(&text), want);
            // One byte per push and every cut in two give the same bytes.
            let bytes = text.as_bytes();
            assert_eq!(
                stream(&bytes.chunks(1).collect::<Vec<_>>()).0,
                want.as_bytes()
            );
            for cut in 0..=bytes.len() {
                assert_eq!(
                    stream(&[&bytes[..cut], &bytes[cut..]]).0,
                    want.as_bytes(),
                    "{cut}"
                );
            }
        }
        // Dates, versions, ranges, names, a UUID, negative numbers and options stay as they are,
        // and a hyphen after a letter still joins the word after it.
        let uuid = "123e4567-e89b-12d3-a456-426614174000";
        let plain = format!(
            "2026-12-21 v1.2-beta 10-20 sha-256 utf-8 {uuid} -5 x=-12 \
            run --model=x --effort=high -v my-DEPLOY_TOKEN={value}"
        );
        assert_eq!(hit(&plain), 0);
        assert_eq!(mask_secrets(&plain), plain.as_str());
    }

    #[test]
    fn a_header_after_a_mention_on_its_line_still_opens_its_block() {
        let (m, mut g) = (marker(), Gen(13));
        let (block, _) = pem(&mut g, "\n", 3, 64, true);
        let rows: Vec<&str> = block.lines().skip(1).take(3).collect();
        // A mention, 220 other bytes and a space, then a real header on the same line.
        let masked = checked(&format!("{}{} {block}\nafter", m.starts, "a".repeat(220)));
        assert!(
            rows.iter().all(|row| !leaks(masked.as_bytes(), row)),
            "{masked}"
        );
        assert!(masked.ends_with("\nafter"));
        // Two mentions 200 bytes apart and the end text 200 bytes later: no key, no hit left.
        let pad = "b".repeat(200);
        let masked = checked(&format!("{}{pad}{}{pad}{}", m.starts, m.starts, m.ends));
        assert!(!masked.contains(&m.starts), "{masked}");
    }

    #[test]
    fn a_numbered_listing_of_a_key_file_in_a_json_string_keeps_no_body_row() {
        let (block, _) = pem(&mut Gen(14), "\n", 3, 64, true);
        let rows: Vec<&str> = block.lines().skip(1).take(3).collect();
        let numbered = block
            .lines()
            .enumerate()
            .map(|(i, line)| format!("{:>6}\t{line}", i + 1));
        let listing = numbered.collect::<Vec<_>>().join("\n");
        let masked = checked(&serde_json::json!({ "output": listing }).to_string());
        assert!(
            rows.iter().all(|row| !leaks(masked.as_bytes(), row)),
            "{masked}"
        );
        assert!(serde_json::from_str::<serde_json::Value>(&masked).is_ok());
    }

    #[test]
    fn the_end_of_a_long_block_never_cuts_a_character() {
        let (header, _) = pem(&mut Gen(15), "\n", 0, 0, false);
        for pad in ["", "a", "aa"] {
            let text = format!("{header}\n{pad}{}", "日".repeat(6000));
            let (all, _) = stream(&[text.as_bytes()]);
            let Ok(out) = String::from_utf8(all) else {
                panic!("{pad:?}: not UTF-8")
            };
            assert!(
                out.ends_with("日日日") && out == mask_secrets(&text),
                "{pad:?}"
            );
        }
    }

    #[test]
    fn a_cut_inside_a_character_neither_splits_nor_loses_it() {
        let mut g = Gen(6);
        let key = shape_key(&mut g, first_shape());
        let text = format!("héllo 日本 🦀 {key} ünd ✓");
        let whole = mask_secrets(&text).into_owned();
        assert!(whole.contains(MARK));
        let bytes = text.as_bytes();
        for cut in 0..=bytes.len() {
            let (all, outs) = stream(&[&bytes[..cut], &bytes[cut..]]);
            assert_eq!(all, whole.as_bytes());
            assert!(
                outs.iter().all(|out| std::str::from_utf8(out).is_ok()),
                "{cut}"
            );
        }
        let raw = [b'a', 0xFF, 0xE6, b'b'];
        let (all, outs) = stream(&[&raw[..2], &raw[2..3], &raw[3..]]);
        assert_eq!(all, raw);
        assert!(
            outs.get(1).is_some_and(Vec::is_empty),
            "the open byte waits"
        );
    }

    #[test]
    fn megabytes_end_in_time_and_a_clean_one_comes_back_borrowed() {
        let clean = PROSE.repeat(MEGABYTE / PROSE.len() + 1);
        assert!(matches!(timed(&clean), Cow::Borrowed(_)));
        let separators = " \n.=\"',:;\t\r".repeat(MEGABYTE / 11 + 1);
        assert!(matches!(timed(&separators), Cow::Borrowed(_)));
        for shape in &pats().key_shapes {
            let repeated = shape.prefix.repeat(MEGABYTE / shape.prefix.len());
            assert_eq!(timed(&repeated), MARK, "{} repeated", shape.prefix);
        }
        let mut g = Gen(7);
        let filler = PROSE.repeat(MEGABYTE / 1000 / PROSE.len() + 1);
        let shapes = &pats().key_shapes;
        let mut keyed = String::new();
        for i in 0..1000 {
            keyed.push_str(&filler);
            keyed.push_str(&shape_key(&mut g, &shapes[i % shapes.len()]));
            keyed.push('\n');
        }
        assert!(keyed.len() >= MEGABYTE);
        let masked = timed(&keyed);
        assert_eq!(masked.matches(MARK).count(), 1000);
        assert!(collect_secret_pattern_hits(&masked).is_empty());
    }

    #[test]
    fn the_stream_never_holds_more_than_the_limit() {
        let open = format!("{}{}", marker().starts, "a".repeat(MEGABYTE));
        let value = format!("DEPLOY_TOKEN={}", "a".repeat(MEGABYTE));
        let prefix = first_shape().prefix.repeat(MEGABYTE / 3);
        // A line that waits `HEADER_LIMIT` bytes for the end text loses its BEGIN marker alone.
        let filler = "a".repeat(HEADER_LIMIT - 1 - marker().starts.len());
        let forced = format!("{}{filler}\\nrest", marker().starts);
        assert_eq!(mask_secrets(&forced), format!("{MARK}{filler}\\nrest"));
        for text in ["a".repeat(MEGABYTE), prefix, open, value, forced] {
            let mut s = MaskedStream::default();
            let mut all = Vec::new();
            for piece in text.as_bytes().chunks(4096) {
                all.extend(s.push(piece));
                assert!(s.window.len() <= HOLD_LIMIT);
            }
            all.extend(s.finish());
            assert_eq!(all, mask_secrets(&text).as_bytes());
        }
    }

    #[test]
    fn patterns_that_do_not_parse_turn_the_whole_text_into_the_mark() {
        let broken = serde_json::from_str::<SecretPatterns>("{\"schema_version\": 1,").ok();
        assert!(broken.is_none());
        let broken = Pats(broken.map(|p| &*Box::leak(Box::new(p))));
        assert_eq!(mask_with(broken, "nothing to hide"), MARK);
        assert_eq!(mask_with(broken, ""), "");
        let mut s = MaskedStream {
            pats: broken,
            ..MaskedStream::default()
        };
        assert_eq!(s.push(b"one "), MARK.as_bytes());
        assert!(s.push(b"two").is_empty() && s.finish().is_empty());
        assert!(s.take_removed());
        let mut empty_prefix = pats().clone();
        if let Some(shape) = empty_prefix.key_shapes.first_mut() {
            shape.prefix.clear();
        }
        let empty_prefix = Pats(Some(&*Box::leak(Box::new(empty_prefix))).filter(|p| usable(p)));
        assert_eq!(mask_with(empty_prefix, "text"), MARK);
    }

    #[test]
    fn repeated_begin_markers_on_one_long_line_promote_in_fifo_order() {
        let m = marker();
        // Pack repeated BEGIN markers without END across >HEADER_LIMIT bytes, ending with a real
        // header + body + END so every queued `later` entry promotes in FIFO order.
        let mut line = String::new();
        for _ in 0..40 {
            line.push_str(&m.starts);
            line.push_str(" filler ");
        }
        line.push_str(&m.starts);
        line.push_str("RSA");
        line.push_str(&m.ends);
        line.push('\n');
        line.push_str("MIIEowIBAAKCAQEAsecretpayload\n");
        line.push_str(&m.ends);
        line.push_str("\nafter");

        let masked = mask_secrets(&line);
        assert!(collect_secret_pattern_hits(&masked).is_empty(), "{masked}");
        assert!(!masked.contains("secretpayload"), "{masked}");
        assert!(masked.ends_with("\nafter"), "{masked}");

        // Streamed chunk-by-chunk matches whole-text masking identically.
        let mut stream = MaskedStream::default();
        let mut streamed = Vec::new();
        for chunk in line.as_bytes().chunks(13) {
            streamed.extend(stream.push(chunk));
        }
        streamed.extend(stream.finish());
        assert_eq!(streamed, masked.as_bytes());
    }
}
