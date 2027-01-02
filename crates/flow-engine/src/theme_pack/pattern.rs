//! The patterns the contract writes for a name (`naming.pack_id`), read as a small regular
//! language: `^` and `$` at the two ends, literal characters, `\` before a sign taken as it
//! is (`\d` is a digit), `.`, classes such as `[a-z0-9_-]` or `[^/]`, groups of alternatives
//! such as `(con|com[0-9])`, and the quantifiers `?`, `*`, `+`, `{n}`, `{m,}` and `{m,n}`.
//! A pattern written with anything else does not read (`None`).
//!
//! The match runs over sets of positions, never by backtracking, so its time grows with the
//! length of the text times the size of the pattern, whatever the pattern.

use std::collections::BTreeSet;

/// The deepest nesting of groups a pattern may have.
const MAX_DEPTH: usize = 8;
/// The largest count a quantifier may write.
const MAX_COUNT: usize = 1_000;

#[derive(Clone, Debug)]
enum Atom {
    Char(char),
    Any,
    Class {
        ranges: Vec<(char, char)>,
        negated: bool,
    },
    Group(Vec<Vec<Piece>>),
}

#[derive(Clone, Debug)]
struct Piece {
    atom: Atom,
    min: usize,
    max: Option<usize>,
}

/// A pattern that read.
#[derive(Clone, Debug)]
pub(super) struct Pattern {
    alternatives: Vec<Vec<Piece>>,
    start: bool,
    end: bool,
}

impl Pattern {
    pub(super) fn parse(text: &str) -> Option<Self> {
        let mut body: Vec<char> = text.chars().collect();
        let start = body.first() == Some(&'^');
        if start {
            body.remove(0);
        }
        let escaped_end = body.len() >= 2 && body.get(body.len() - 2) == Some(&'\\');
        let end = body.last() == Some(&'$') && !escaped_end;
        if end {
            body.pop();
        }
        let mut parser = Parser {
            chars: body,
            pos: 0,
        };
        let alternatives = parser.alternatives(0)?;
        // An anchor binds to one alternative only: `^a|b` is not `^(a|b)`, so it does not read.
        if parser.pos != parser.chars.len() || ((start || end) && alternatives.len() > 1) {
            return None;
        }
        Some(Self {
            alternatives,
            start,
            end,
        })
    }

    pub(super) fn matches(&self, text: &str) -> bool {
        let chars: Vec<char> = text.chars().collect();
        let from: BTreeSet<usize> = if self.start {
            BTreeSet::from([0])
        } else {
            (0..=chars.len()).collect()
        };
        let ends = alternatives(&self.alternatives, &chars, &from);
        if self.end {
            ends.contains(&chars.len())
        } else {
            !ends.is_empty()
        }
    }
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += 1;
        Some(c)
    }

    fn alternatives(&mut self, depth: usize) -> Option<Vec<Vec<Piece>>> {
        let mut alternatives = vec![self.sequence(depth)?];
        while self.peek() == Some('|') {
            self.pos += 1;
            alternatives.push(self.sequence(depth)?);
        }
        Some(alternatives)
    }

    fn sequence(&mut self, depth: usize) -> Option<Vec<Piece>> {
        let mut pieces = Vec::new();
        while let Some(c) = self.peek() {
            if c == '|' || c == ')' {
                break;
            }
            let atom = self.atom(depth)?;
            let (min, max) = self.quantifier()?;
            pieces.push(Piece { atom, min, max });
        }
        Some(pieces)
    }

    fn atom(&mut self, depth: usize) -> Option<Atom> {
        match self.next()? {
            '(' => {
                if depth >= MAX_DEPTH || self.peek() == Some('?') {
                    return None;
                }
                let inner = self.alternatives(depth + 1)?;
                (self.next()? == ')').then_some(Atom::Group(inner))
            }
            '[' => self.class(),
            '.' => Some(Atom::Any),
            '\\' => match self.next()? {
                'd' => Some(Atom::Class {
                    ranges: vec![('0', '9')],
                    negated: false,
                }),
                c if c.is_ascii_punctuation() => Some(Atom::Char(c)),
                _ => None,
            },
            '^' | '$' | '*' | '+' | '?' | '{' | '}' | ')' | ']' | '|' => None,
            c => Some(Atom::Char(c)),
        }
    }

    /// One character of a class: itself, or the sign after `\`.
    fn class_char(&mut self) -> Option<char> {
        match self.next()? {
            '\\' => self.next().filter(char::is_ascii_punctuation),
            c => Some(c),
        }
    }

    fn class(&mut self) -> Option<Atom> {
        let negated = self.peek() == Some('^');
        if negated {
            self.pos += 1;
        }
        let mut ranges = Vec::new();
        loop {
            if self.peek() == Some(']') && !ranges.is_empty() {
                self.pos += 1;
                break;
            }
            if self.peek() == Some('\\') && self.chars.get(self.pos + 1) == Some(&'d') {
                self.pos += 2;
                ranges.push(('0', '9'));
                continue;
            }
            let low = self.class_char()?;
            let ranged =
                self.peek() == Some('-') && self.chars.get(self.pos + 1).is_some_and(|c| *c != ']');
            if ranged {
                self.pos += 1;
                let high = self.class_char()?;
                if high < low {
                    return None;
                }
                ranges.push((low, high));
            } else {
                ranges.push((low, low));
            }
        }
        Some(Atom::Class { ranges, negated })
    }

    fn count(&mut self) -> Option<usize> {
        let mut n: usize = 0;
        let mut digits = 0;
        while let Some(d) = self.peek().and_then(|c| c.to_digit(10)) {
            self.pos += 1;
            digits += 1;
            n = n.checked_mul(10)?.checked_add(usize::try_from(d).ok()?)?;
            if n > MAX_COUNT {
                return None;
            }
        }
        (digits > 0).then_some(n)
    }

    fn quantifier(&mut self) -> Option<(usize, Option<usize>)> {
        let quantified = match self.peek() {
            Some('?') => (0, Some(1)),
            Some('*') => (0, None),
            Some('+') => (1, None),
            Some('{') => {
                self.pos += 1;
                let min = self.count()?;
                let max = if self.peek() == Some(',') {
                    self.pos += 1;
                    if self.peek() == Some('}') {
                        None
                    } else {
                        Some(self.count()?)
                    }
                } else {
                    Some(min)
                };
                if self.next()? != '}' || max.is_some_and(|max| max < min) {
                    return None;
                }
                return Some((min, max));
            }
            Some(_) | None => return Some((1, Some(1))),
        };
        self.pos += 1;
        Some(quantified)
    }
}

fn alternatives(alts: &[Vec<Piece>], chars: &[char], from: &BTreeSet<usize>) -> BTreeSet<usize> {
    alts.iter()
        .flat_map(|pieces| sequence(pieces, chars, from.clone()))
        .collect()
}

fn sequence(pieces: &[Piece], chars: &[char], mut at: BTreeSet<usize>) -> BTreeSet<usize> {
    for piece in pieces {
        if at.is_empty() {
            break;
        }
        at = repeat(piece, chars, &at);
    }
    at
}

/// The positions a piece can end at, from each position of `from`.
fn repeat(piece: &Piece, chars: &[char], from: &BTreeSet<usize>) -> BTreeSet<usize> {
    let max = piece.max.unwrap_or(usize::MAX);
    let mut reached = BTreeSet::new();
    let mut current = from.clone();
    let mut times = 0;
    loop {
        if times >= piece.min {
            let before = reached.len();
            reached.extend(current.iter().copied());
            // Past the least count, a round that reaches nothing new never will.
            if times > piece.min && reached.len() == before {
                break;
            }
        }
        if times >= max {
            break;
        }
        let next = step(&piece.atom, chars, &current);
        if next.is_empty() {
            break;
        }
        current = next;
        times += 1;
    }
    reached
}

fn step(atom: &Atom, chars: &[char], from: &BTreeSet<usize>) -> BTreeSet<usize> {
    let fits = |c: char| match atom {
        Atom::Char(want) => c == *want,
        Atom::Any => true,
        Atom::Class { ranges, negated } => {
            ranges.iter().any(|(low, high)| (*low..=*high).contains(&c)) != *negated
        }
        Atom::Group(_) => false,
    };
    match atom {
        Atom::Group(alts) => alternatives(alts, chars, from),
        Atom::Char(_) | Atom::Any | Atom::Class { .. } => from
            .iter()
            .filter(|&&p| chars.get(p).is_some_and(|c| fits(*c)))
            .map(|p| p + 1)
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::Pattern;

    fn reads(pattern: &str) -> Result<Pattern, String> {
        Pattern::parse(pattern).ok_or_else(|| format!("{pattern} does not read"))
    }

    #[test]
    fn the_patterns_of_the_contract_read_and_match_as_written() -> Result<(), String> {
        let id = reads("^[a-z][a-z0-9_-]{1,39}$")?;
        for good in [
            "ab",
            "kiln",
            "ink_2",
            "a-b",
            &format!("a{}", "b".repeat(39)),
        ] {
            assert!(id.matches(good), "{good}");
        }
        for bad in [
            "",
            "a",
            "2a",
            "Ab",
            "a b",
            "a.b",
            "ab/",
            &format!("a{}", "b".repeat(40)),
        ] {
            assert!(!id.matches(bad), "{bad}");
        }
        let device = reads("^(con|prn|aux|nul|com[0-9]|lpt[0-9])$")?;
        for name in ["con", "nul", "com0", "lpt9"] {
            assert!(device.matches(name), "{name}");
        }
        for name in ["cons", "com", "com10", "xcon", "lpt"] {
            assert!(!device.matches(name), "{name}");
        }
        Ok(())
    }

    #[test]
    fn the_small_language_holds_its_edges() -> Result<(), String> {
        assert!(reads("ab")?.matches("xaby"));
        assert!(!reads("^ab")?.matches("xab"));
        assert!(reads("^a(b|)*c{2,}$")?.matches("abbbcc"));
        assert!(!reads("^a(b|)*c{2,}$")?.matches("abbbc"));
        assert!(reads(r"^\d+\.\d$")?.matches("12.5"));
        assert!(reads("^[^/]+$")?.matches("a-b"));
        assert!(!reads("^[^/]+$")?.matches("a/b"));
        assert!(reads("^(a|b)?$")?.matches(""));
        // Nested repetition stays quick: sets of positions, never backtracking.
        assert!(!reads("^(a*)*b$")?.matches(&"a".repeat(5_000)));
        for unread in [
            "(?=a)", "^a|b$", "[z-a]", "a{2,1}", "a{5000}", r"\w", "(a", "a)", "*a",
        ] {
            assert!(Pattern::parse(unread).is_none(), "{unread}");
        }
        Ok(())
    }
}
