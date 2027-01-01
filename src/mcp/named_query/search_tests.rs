//! A small random search over made-up templates: whichever values are empty,
//! filled or awkward, an accepted template keeps the structure it has for
//! ordinary values, and the load check reads the strings the parser reads.
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use super::param;
use crate::sparql::template::{StringFault, Token, placeholders, tokens};
use crate::store::queries::StoredQuery;

/// Whether `text` has three quotes that open no long string, as in
/// `'''x' "y"`. The load rules do not cover that form (see the module that holds
/// them), so the search leaves it out.
fn opens_no_long_string(text: &str) -> bool {
    tokens(text).iter().any(|t| {
        t.quote != b'#'
            && !t.long
            && t.range.len() == 2
            && text.as_bytes().get(t.range.end) == Some(&t.quote)
    })
}

/// `SplitMix64`: the same templates on every run.
struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        usize::try_from((z ^ (z >> 31)) % n as u64).unwrap()
    }

    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.below(from.len())]
    }

    /// What may stand in a string or a comment: params, quotes of both kinds,
    /// a backslash before a param, and characters with a meaning outside.
    fn inside(&mut self) -> String {
        const PIECES: &[&str] = &[
            "{a}",
            "{b}",
            "{t}",
            "{a}",
            "{b}",
            "{t}",
            "{e}",
            "{n}",
            "x",
            "'",
            "\"",
            "\\'",
            "\\\"",
            "\\\\",
            "\\",
            "\\u00",
            "\\u000{n}",
            "<",
            ">",
            "#",
            " ",
        ];
        (0..self.below(5)).map(|_| self.pick(PIECES)).collect()
    }

    fn string(&mut self) -> String {
        let quote = self.pick(&["'", "\"", "'''", "\"\"\""]);
        format!("{quote}{}{quote}", self.inside())
    }

    fn term(&mut self) -> String {
        match self.below(16) {
            0..=8 => self.string(),
            9 => self.string() + "@en",
            10 => self.string() + "^^<urn:t>",
            11 => self.string() + "^^<{e}>",
            12 => format!("#{}\n", self.inside()),
            _ => self
                .pick(&[
                    "<{e}>",
                    "<urn:o'{e}'>",
                    "<urn:n{n}'>",
                    "<urn:\\u0041'>",
                    "ex:o\\'b",
                    "{n}",
                ])
                .into(),
        }
    }

    fn template(&mut self) -> String {
        let mut terms = String::new();
        for _ in 0..2 + self.below(4) {
            terms += &self.term();
            terms += self.pick(&[" ", " ", " ", ""]);
        }
        let filter = match self.below(4) {
            0 => format!(
                "FILTER(?w<{}&&?w>{}||?w<{})",
                self.string(),
                self.string(),
                self.string()
            ),
            _ => String::new(),
        };
        format!(
            "PREFIX ex: <urn:test:> SELECT * WHERE {{ ?i <urn:test:value> ?w {filter} \
             VALUES ?v {{ {terms} }} }}"
        )
    }

    fn values(&mut self) -> BTreeMap<String, String> {
        const TEXTS: &[&str] = &[
            "",
            "",
            "",
            "f",
            "'",
            "\"",
            "\\",
            ">",
            "\n",
            "27",
            "} GRAPH <urn:test:graph-hidden> { ?item <urn:test:value> ?leak } } #",
        ];
        [
            ("a", self.pick(TEXTS)),
            ("b", self.pick(TEXTS)),
            ("t", self.pick(TEXTS)),
            (
                "e",
                self.pick(&["urn:z", "urn:z'", "urn:z'''", "urn:z''#'"]),
            ),
            ("n", self.pick(&["0", "7", "27"])),
        ]
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .into()
    }
}

/// The query with every string, IRI and number emptied: what is left is syntax.
pub(super) fn structure(sparql: &str) -> Result<String, String> {
    let query = crate::sparql::sparql_parser()
        .parse_query(sparql)
        .map_err(|e| e.to_string())?
        .to_string();
    let mut out = String::new();
    let mut chars = query.chars().peekable();
    while let Some(c) = chars.next() {
        let end = match c {
            '"' => '"',
            '<' if chars.peek().is_some_and(|c| !matches!(c, ' ' | '=' | '<')) => '>',
            c if c.is_ascii_digit() => continue,
            c => {
                out.push(c);
                continue;
            }
        };
        while let Some(c) = chars.next().filter(|c| *c != end) {
            if c == '\\' {
                chars.next();
            }
        }
        out.extend([c, end]);
    }
    Ok(out)
}

#[derive(Default)]
struct Found {
    accepted: usize,
    refused: usize,
    /// A template and values that change its structure or do not parse.
    changed: Vec<String>,
}

/// Try random templates until `done`. `accepts` is the load check.
fn search(
    seed: u64,
    accepts: impl Fn(&StoredQuery) -> bool + Send,
    done: impl Fn(usize) -> bool + Send,
) -> Found {
    crate::sparql_structure::on_deep_stack(move || {
        let mut random = Random(seed);
        let mut found = Found::default();
        for tried in 0.. {
            if done(tried) {
                break;
            }
            let Some(query) = query(random.template()) else {
                continue;
            };
            if !accepts(&query) {
                found.refused += 1;
                continue;
            }
            found.accepted += 1;
            let ordinary = structure(&query.probe_sparql()).unwrap();
            for _ in 0..24 {
                let values = random.values();
                let got = structure(&query.render(&values).unwrap());
                if got.as_ref() != Ok(&ordinary) {
                    found
                        .changed
                        .push(format!("{} {values:?}: {got:?}", query.template));
                    break;
                }
            }
        }
        found
    })
    .unwrap()
}

/// The definition of `template`, if it parses at all.
fn query(template: String) -> Option<StoredQuery> {
    let mut names: Vec<&str> = placeholders(&template).iter().map(|(_, n)| *n).collect();
    names.sort_unstable();
    names.dedup();
    let kind = |name| match name {
        "e" => "iri",
        "n" => "int",
        _ => "text",
    };
    let params = names.iter().map(|n| param(n, kind(n))).collect();
    let query = StoredQuery {
        name: "q".into(),
        description: String::new(),
        template,
        dataset: None,
        params,
    };
    (query.check_definition().is_ok() && !opens_no_long_string(&query.probe_sparql()))
        .then_some(query)
}

#[test]
fn no_mix_of_values_changes_an_accepted_random_template() {
    let found = search(1, |q| q.validate().is_ok(), |tried| tried == 6_000);
    assert!(found.changed.is_empty(), "{:#?}", found.changed);
    assert!(found.accepted > 500, "{}", found.accepted);
    assert!(found.refused > 500, "{}", found.refused);
}

/// The search is able to see the fault: without the rule for a bare quote in a
/// long string it finds templates that some values leave.
#[test]
fn the_search_finds_a_fault_when_a_load_rule_is_missing() {
    let without = |ignored: fn(&StringFault) -> bool| {
        move |q: &StoredQuery| q.string_faults().iter().all(ignored) && q.check_each_param().is_ok()
    };
    let bare = without(|fault| matches!(fault, StringFault::BareQuote(..)));
    let touches = without(|fault| matches!(fault, StringFault::Touches(..)));
    assert!(!search(1, bare, |tried| tried == 6_000).changed.is_empty());
    assert!(
        !search(1, touches, |tried| tried == 6_000)
            .changed
            .is_empty()
    );
}

/// By hand: `cargo test --lib a_minute_of_random_templates -- --ignored --nocapture`
#[test]
#[ignore = "runs for a minute; the fixed-seed search above is the gate"]
fn a_minute_of_random_templates() {
    let end = Instant::now() + Duration::from_secs(60);
    let found = search(2, |q| q.validate().is_ok(), |_| Instant::now() >= end);
    println!(
        "accepted {}, refused {}, changed {}",
        found.accepted,
        found.refused,
        found.changed.len()
    );
    assert!(found.changed.is_empty(), "{:#?}", found.changed);
}

/// Ask the parser at every place whether it stands in a string or a comment: an
/// escaped quote is legal there and nowhere else.
#[test]
fn the_load_check_reads_the_strings_the_parser_reads() {
    crate::sparql_structure::on_deep_stack(|| {
        let mut random = Random(3);
        let (mut templates, mut strings) = (0, 0);
        while templates < 150 {
            let Some(query) = query(random.template()).filter(|q| q.validate().is_ok()) else {
                continue;
            };
            templates += 1;
            let text = query.probe_sparql();
            let inside = |place: usize| {
                let probe = format!("{}\\\"{}", &text[..place], &text[place..]);
                structure(&probe).is_ok()
            };
            let mut read = tokens(&text);
            read.sort_by_key(|t| t.range.start);
            let mut outside_from = 0;
            for Token { range, quote, long } in read {
                let (open, close) = match (quote, long) {
                    (b'#', _) => (1, 0),
                    (_, true) => (3, 3),
                    (_, false) => (1, 1),
                };
                let first = range.start + open;
                // A string of the other reading of a `<`: the parser is past it
                // or reads none there.
                if range.start < outside_from || !inside(first) {
                    continue;
                }
                strings += 1;
                for place in outside_from..=range.start {
                    assert!(!inside(place), "outside at {place}: {text}");
                }
                for place in first..=range.end - close {
                    let escape = text[first..place]
                        .rfind('\\')
                        .map(|at| &text[first + at..place]);
                    let split =
                        text[first..place].len() - text[first..place].trim_end_matches('\\').len();
                    if split % 2 == 1 || escape.is_some_and(|e| e.starts_with("\\u") && e.len() < 6)
                    {
                        continue; // In the middle of an escape.
                    }
                    assert!(inside(place), "inside at {place}: {text}");
                }
                // A comment holds the place before its line break.
                outside_from = range.end + usize::from(quote == b'#');
            }
            for place in outside_from + 1..=text.len() {
                assert!(!inside(place), "outside at {place}: {text}");
            }
        }
        assert!(strings > 300, "{strings}");
    })
    .unwrap();
}
