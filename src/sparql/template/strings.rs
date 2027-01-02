//! Where the strings of a query text begin and end, read as the parser reads
//! them, and three rules at load for templates whose strings a value can move.
//!
//! The rules are early advice, NOT what keeps a value a value. That is the
//! check at every ask, [`super::intended`]. The rules tell the author, while
//! the author is present, what an ask would otherwise refuse for some values.
//!
//! # What the rules are for
//!
//! They look at the text that the parser reads. A step that changes the filled
//! text before the parser is not covered: `dotted_names` in
//! [`crate::sparql_structure`] is one, and templates that pass all three rules
//! can still be refused at an ask because of it.
//!
//! In the parser's own reading, the FIXED text of an accepted template is to
//! decide where every string, IRI and comment begins and ends:
//!
//! - **Where a string begins.** Only fixed text and numbers stand outside
//!   strings, IRIs and comments, so the quotes there are the same whatever the
//!   values are. An EMPTY value could add one: the quotes around it and one
//!   directly beside the string are three in a row. That is refused as
//!   [`StringFault::Touches`]. For three in a row the parser looks for the
//!   closing three through the whole rest of the text, also through comments and
//!   strings of the OTHER kind, and reads an empty string only if it finds none.
//!   In the fixed text it always finds them, or the template is refused as
//!   [`StringFault::NoLongString`].
//! - **In a string.** It ends at the first bare quote of its own kind, a long
//!   one at the first three in a row. A rendered value brings none: a `text` is
//!   escaped, an `iri` is refused in single quotes and cannot hold `"`, and an
//!   `int` is digits and a minus. An empty value can only join bare quotes of
//!   the fixed text. A long string that holds a param has none, or it is refused
//!   as [`StringFault::BareQuote`]; a short one never has. So a string ends at
//!   its own closing quotes for all values, and the parser meets those before
//!   anything behind them.
//! - **After a backslash.** An ordinary value completes no escape, so the
//!   template does not parse at load. The exception is a number that ends a
//!   `\u` escape. The parser decodes that one after it has found the end of the
//!   string, so the character it names is part of the value, even a quote. A
//!   number that does not fit there is a syntax error, in a long string too: the
//!   short one that the parser tries next holds the same escape.
//! - **In an IRI.** It ends at the first `>`, which no `iri` and no number
//!   holds. A `text` is refused there.
//! - **In a comment.** It ends at a line break, which no rendered value holds.
//! - **Elsewhere.** Only an `int` is accepted. It can become part of a name or
//!   number that it touches, and begins no string, IRI or comment.
//!
//! An empty value can still put three quotes in a row in a comment or in a
//! string of the other kind, as in `"'{b}''"`. They do not matter. Only an opener
//! that has not found its end looks there, and none is left: each one in the
//! fixed text finds its own end first, and no value adds one.
//!
//! No step depends on the values of the other params, so the load check tries
//! one param at a time.
use std::collections::BTreeMap;
use std::ops::Range;

/// Why the strings of a template are refused at load. The first two are about a
/// string that holds a param, and carry it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StringFault {
    /// Another quote character stands directly before or after it. An empty
    /// value would join them: `'{t}''y'` becomes `'''y'`, a long string.
    Touches(String),
    /// A long string with a bare quote of its own kind. An empty value would
    /// join that with the closing ones: `'''{a}'{b}'''`.
    BareQuote(String, char),
    /// Three quotes that open no long string but an empty one, as in `'''x'`,
    /// anywhere in a template with params. It carries the quotes. An empty value
    /// further on could complete the closing three: `'''x' "'{a}''"`.
    NoLongString(String),
}

impl std::fmt::Display for StringFault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Touches(string) => write!(
                f,
                "the string {string} holds a param and touches another quote. An \
                 empty value would join the quotes and move where the strings \
                 begin and end. Put a space between the two strings."
            ),
            Self::BareQuote(string, quote) => write!(
                f,
                "the string {string} holds a param and a bare {quote}. An empty \
                 value can join that quote with the closing ones and end the \
                 string early. Write \\{quote} instead."
            ),
            Self::NoLongString(quotes) => write!(
                f,
                "{quotes} opens no triple-quoted string here. It is an empty \
                 string that touches the next one, and an empty value further on \
                 could complete a triple-quoted one. Put a space between the two \
                 strings."
            ),
        }
    }
}

/// Every [`StringFault`] of `template`. `values` are ordinary ones, with which
/// the template parses.
pub(crate) fn string_faults(template: &str, values: &BTreeMap<&str, String>) -> Vec<StringFault> {
    let (text, holes) = super::fill_at(template, values);
    // The place in the template of a place in the text outside every value.
    let at = |place: usize| {
        let before = holes.iter().rev().find(|hole| hole.value.end <= place);
        before.map_or(place, |hole| hole.placeholder.end + place - hole.value.end)
    };
    let bytes = text.as_bytes();
    let is_quote = |i: usize| matches!(bytes.get(i), Some(b'\'' | b'"'));
    let mut out = Vec::new();
    for Token { range, quote, long } in tokens(&text) {
        if quote == b'#' || holes.is_empty() {
            continue;
        }
        let three = [quote; 3];
        if !long && bytes[range.start..].starts_with(&three) {
            let quotes = three.map(char::from).iter().collect();
            out.push(StringFault::NoLongString(quotes));
        }
        if !holes.iter().any(|h| range.contains(&h.value.start)) {
            continue;
        }
        let string = || template[at(range.start)..at(range.end)].to_string();
        if is_quote(range.end) || range.start.checked_sub(1).is_some_and(is_quote) {
            out.push(StringFault::Touches(string()));
        }
        if long && has_bare(&bytes[range.start + 3..range.end - 3], quote) {
            out.push(StringFault::BareQuote(string(), quote.into()));
        }
    }
    out
}

/// A string with its quotes, or a comment (`quote` is then `#`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Token {
    pub(crate) range: Range<usize>,
    pub(crate) quote: u8,
    pub(crate) long: bool,
}

/// The strings and comments of `text`, in the order found.
///
/// `<` begins an IRI or is an operator, and only the grammar tells which:
/// `<'a'&&?y>` is a legal IRI, and two comparisons in `?x<'a'&&?y>'z'`. Where
/// that decides what is a string, BOTH readings are followed, so the result
/// holds the strings the parser reads and, rarely, some it does not. A reading
/// stops at a quote that begins no string; the parser's own never does.
pub(crate) fn tokens(text: &str) -> Vec<Token> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut seen = vec![false; b.len()];
    let mut readings = vec![0];
    while let Some(mut i) = readings.pop() {
        while i < b.len() && !std::mem::replace(&mut seen[i], true) {
            let start = i;
            match b[i] {
                b'#' => {
                    let line = b[i..].iter().position(|c| matches!(c, b'\r' | b'\n'));
                    i = line.map_or(b.len(), |len| i + len);
                    out.push(Token {
                        range: start..i,
                        quote: b'#',
                        long: false,
                    });
                }
                b'<' => match iri_end(b, i) {
                    Some(end) => {
                        if may_be_operator(&b[i + 1..end]) {
                            readings.push(i + 1);
                        }
                        i = end + 1;
                    }
                    None => i += 1,
                },
                // An escape in a prefixed name.
                b'\\' => i += 2,
                quote @ (b'\'' | b'"') => {
                    // The parser tries the long form first. Three quotes that
                    // begin no long string are an empty one and the next.
                    let long = b[i..].starts_with(&[quote; 3]);
                    let end = long.then(|| string_end(text, i + 3, quote, true));
                    let (end, long) = match end.flatten() {
                        Some(end) => (end, true),
                        None => match string_end(text, i + 1, quote, false) {
                            Some(end) => (end, false),
                            None => break,
                        },
                    };
                    i = end;
                    out.push(Token {
                        range: start..i,
                        quote,
                        long,
                    });
                }
                _ => i += 1,
            }
        }
    }
    out
}

/// The `>` that ends an IRI starting at `i`. It may hold escapes.
fn iri_end(b: &[u8], i: usize) -> Option<usize> {
    let illegal = |c: &u8| {
        matches!(
            c,
            b'<' | b'>' | b'"' | b'{' | b'}' | b'|' | b'^' | b'`' | ..=b' '
        )
    };
    let end = i + 1 + b[i + 1..].iter().position(illegal)?;
    (b[end] == b'>').then_some(end)
}

/// Whether the inside of an IRI, read as an expression after `<`, would begin a
/// string or a comment. `//` stands in no expression, which settles it for an
/// `http://` IRI.
fn may_be_operator(iri: &[u8]) -> bool {
    iri.iter()
        .position(|c| matches!(c, b'\'' | b'#'))
        .is_some_and(|first| !iri[..first].windows(2).any(|pair| pair == b"//"))
}

/// The place after the closing quotes of a string whose inside starts at `i`.
fn string_end(text: &str, mut i: usize, quote: u8, long: bool) -> Option<usize> {
    let b = text.as_bytes();
    loop {
        match *b.get(i)? {
            b'\\' => i = escape_end(text, i)?,
            c if c == quote && !long => return Some(i + 1),
            c if c == quote && b[i..].starts_with(&[quote; 3]) => return Some(i + 3),
            b'\r' | b'\n' if !long => return None,
            _ => i += 1,
        }
    }
}

/// The place after the escape at `i`; `None` if it is not one.
fn escape_end(text: &str, i: usize) -> Option<usize> {
    let digits = match text.as_bytes().get(i + 1)? {
        b't' | b'b' | b'n' | b'r' | b'f' | b'"' | b'\'' | b'\\' => return Some(i + 2),
        b'u' => 4,
        b'U' => 8,
        _ => return None,
    };
    let hex = text.get(i + 2..i + 2 + digits)?;
    let hex = hex.bytes().all(|c| c.is_ascii_hexdigit()).then_some(hex)?;
    char::from_u32(u32::from_str_radix(hex, 16).ok()?)?;
    Some(i + 2 + digits)
}

fn has_bare(inside: &[u8], quote: u8) -> bool {
    let mut escaped = false;
    inside.iter().any(|&c| {
        let bare = c == quote && !escaped;
        escaped = c == b'\\' && !escaped;
        bare
    })
}
