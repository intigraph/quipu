//! A small random search over made-up templates: whichever values are empty,
//! filled or awkward, a query that an ask lets run has the structure it has for
//! ordinary values. The search parses with the steps of a real run, and looks
//! at the structure in a way of its own.
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use super::intended_tests::unchecked;
use super::param;
use crate::sparql::template::{StringFault, Token, placeholders, tokens};
use crate::store::queries::StoredQuery;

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
            // Three quotes in a row once the value is empty.
            "'{b}'' ",
            "\"{b}\"\" ",
            // A name that is spelled anew before the parser reads the text.
            "\n ex:x.y.z ",
        ];
        (0..self.below(5)).map(|_| self.pick(PIECES)).collect()
    }

    fn string(&mut self) -> String {
        let quote = self.pick(&["'", "\"", "'''", "\"\"\""]);
        format!("{quote}{}{quote}", self.inside())
    }

    fn term(&mut self) -> String {
        match self.below(18) {
            0..=8 => self.string(),
            // An empty string that touches the next one.
            16..=17 => self.pick(&["'''x'", "\"\"\"x\""]).into(),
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
        let filter = match self.below(5) {
            // `<5&&?w='…>` can be read as an IRI.
            1 => format!("FILTER(?w<5&&?w={}||true)", self.string()),
            0 => format!(
                "FILTER(?w<{}&&?w>{}||?w<{})",
                self.string(),
                self.string(),
                self.string()
            ),
            _ => String::new(),
        };
        // A name with a number in it, which a `*` sorts by its value, and
        // aggregates, which the parser names at random.
        let (columns, more, end) = match self.below(6) {
            0 => ("*", "?i ?p ?w5, ?w{n} .", ""),
            1 => ("DISTINCT *", "{ SELECT * { ?i ?p ?w{n}, ?w5 } }", "LIMIT 9"),
            2 => ("?w5 ?w{n} ?i", "?i ?p ?w5, ?w{n} .", ""),
            3 => ("(COUNT(*) AS ?c) (MAX(?w) AS ?m)", "", "LIMIT {n}"),
            4 => (
                "?w{n} (SUM(IF(?w = '{a}', {n}, 1)) AS ?c)",
                "?i ?p ?w{n} .",
                "GROUP BY ?w{n} (STR(?w)) HAVING(COUNT(*) > {n})",
            ),
            _ => ("*", "", ""),
        };
        format!(
            "PREFIX ex: <urn:test:> SELECT {columns} WHERE {{ ?i <urn:test:value> ?w . \
             {more} {filter} VALUES ?v {{ {terms} }} }} {end}"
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
            ("n", self.pick(&["0", "7", "27", "100000", "70000", "-5"])),
        ]
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .into()
    }
}

/// The query with every string, IRI and number emptied: what is left is syntax.
/// A minus before a number is a part of it, and a made-up name has none.
pub(super) fn structure(sparql: &str) -> Result<String, String> {
    let query = crate::sparql_structure::parse_query(crate::sparql::sparql_parser(), sparql)
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?
        .to_string();
    let mut out = String::new();
    let mut chars = query.chars().peekable();
    while let Some(c) = chars.next() {
        let end = match c {
            '"' => '"',
            '<' if chars.peek().is_some_and(|c| !matches!(c, ' ' | '=' | '<')) => '>',
            c if c.is_ascii_digit() => continue,
            '-' if chars.peek().is_some_and(char::is_ascii_digit) => continue,
            '?' => {
                let mut name = String::new();
                while let Some(c) = chars.next_if(|c| c.is_ascii_alphanumeric() || *c == '_') {
                    name.push(c);
                }
                out.push('?');
                if name.len() < 16 || !name.bytes().all(|c| c.is_ascii_hexdigit()) {
                    out.extend(name.chars().filter(|c| !c.is_ascii_digit()));
                }
                continue;
            }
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
    stopped: usize,
    /// Refused asks of a good question: the template passes the load rules and
    /// the text has the structure of ordinary values.
    stopped_good: Vec<String>,
    /// The same for a template that the load rules refuse. There a quote can
    /// move from one string to the next, which changes values and no structure.
    stopped_unsafe: usize,
    /// A template and values that run with another structure or do not parse.
    changed: Vec<String>,
}

type Values = BTreeMap<String, String>;
/// How an ask fills a template: `None` is a refusal.
type Fill = fn(&StoredQuery, &Values) -> Option<String>;
const ASK: Fill = |query, values| query.render(values).ok();
const UNCHECKED: Fill = |query, values| Some(unchecked(query, values));

/// Try random templates until `done`. `accepts` is the load check.
fn search(
    seed: u64,
    accepts: impl Fn(&StoredQuery) -> bool + Send,
    fill: Fill,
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
            let loads = query.validate().is_ok();
            let ordinary = structure(&query.probe_sparql()).unwrap();
            for _ in 0..24 {
                let values = random.values();
                let Some(text) = fill(&query, &values) else {
                    found.stopped += 1;
                    // A number in an escape is refused although it parses.
                    let escape = query.template.split("\\u").skip(1).any(|rest| {
                        rest.trim_start_matches(|c: char| c.is_ascii_hexdigit())
                            .starts_with("{n}")
                    });
                    let same = || structure(&unchecked(&query, &values)).as_ref() == Ok(&ordinary);
                    if !escape && same() {
                        if loads {
                            let stopped = format!("{} {values:?}", query.template);
                            found.stopped_good.push(stopped);
                        } else {
                            found.stopped_unsafe += 1;
                        }
                    }
                    continue;
                };
                let got = structure(&text);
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
    query.check_definition().is_ok().then_some(query)
}

#[test]
fn no_mix_of_values_changes_an_accepted_random_template() {
    let found = search(1, |q| q.validate().is_ok(), ASK, |tried| tried == 6_000);
    assert!(found.changed.is_empty(), "{:#?}", found.changed);
    assert!(found.stopped_good.is_empty(), "{:#?}", found.stopped_good);
    assert!(found.accepted > 500, "{}", found.accepted);
    assert!(found.refused > 500, "{}", found.refused);
}

/// The check at the ask needs no load rule: nothing that it lets run has
/// another structure, whatever the template.
#[test]
fn no_mix_of_values_changes_any_random_template() {
    let found = search(1, |_| true, ASK, |tried| tried == 6_000);
    assert!(found.changed.is_empty(), "{:#?}", found.changed);
    assert!(found.stopped_good.is_empty(), "{:#?}", found.stopped_good);
    assert!(found.accepted > 2_000, "{}", found.accepted);
    assert!(found.stopped > 1_000, "{}", found.stopped);
}

/// And the load rules are not enough: without the check, templates that pass all
/// of them change.
#[test]
fn the_search_finds_a_fault_when_the_check_at_the_ask_is_missing() {
    let found = search(
        1,
        |q| q.validate().is_ok(),
        UNCHECKED,
        |tried| tried == 6_000,
    );
    println!("without the check: {} changed", found.changed.len());
    assert!(!found.changed.is_empty());
}

/// The search is able to see the fault: without any one of the three rules for
/// strings it finds templates that some values leave.
#[test]
fn the_search_finds_a_fault_when_a_load_rule_is_missing() {
    type Ignored = fn(&StringFault) -> bool;
    let rules: [(&str, Ignored); 3] = [
        ("touches", |f| matches!(f, StringFault::Touches(..))),
        ("bare quote", |f| matches!(f, StringFault::BareQuote(..))),
        ("no long string", |f| {
            matches!(f, StringFault::NoLongString(..))
        }),
    ];
    for (rule, ignored) in rules {
        let accepts = move |q: &StoredQuery| {
            q.string_faults().iter().all(ignored) && q.check_each_param().is_ok()
        };
        let found = search(1, accepts, UNCHECKED, |tried| tried == 6_000);
        println!("without '{rule}': {} changed", found.changed.len());
        assert!(!found.changed.is_empty(), "{rule}");
    }
}

/// By hand: `cargo test --lib a_minute_of_random_templates -- --ignored --nocapture`
#[test]
#[ignore = "runs for a minute; the fixed-seed search above is the gate"]
fn a_minute_of_random_templates() {
    let end = Instant::now() + Duration::from_secs(60);
    let found = search(2, |_| true, ASK, |_| Instant::now() >= end);
    println!(
        "templates {}, asks {}, refused {}, good asks refused {}, \
         refused with the same structure by a template that does not load {}, changed {}",
        found.accepted,
        24 * found.accepted,
        found.stopped,
        found.stopped_good.len(),
        found.stopped_unsafe,
        found.changed.len()
    );
    assert!(found.stopped_good.is_empty(), "{:#?}", found.stopped_good);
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
