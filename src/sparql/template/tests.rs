//! The comparison with names that the parser makes up. They are random, so a
//! test that waits for an unlucky one proves nothing: here each is set by hand.
use spargebra::Query;
use spargebra::algebra::{Expression, GraphPattern};
use spargebra::term::{TermPattern, Variable};

use super::canonical::{Values, canonical};
use crate::sparql::sparql_parser;
use crate::sparql_structure::parse_query;

const MARKER: &str = "70000";
/// What the parser may make up, with the marker at each end and inside.
const MADE_UP: [&str; 4] = [
    "0a70000bcdef0123456789abcdef0123",
    "70000bcdef0123456789abcdef012345",
    "abcdef0123456789abcdef0123470000",
    "a70000bcdef0123456789abcdef0123",
];
const OTHER: &str = "ffeeddccbbaa99887766554433221100";

fn parse(text: &str) -> Query {
    parse_query(sparql_parser(), text).unwrap().unwrap()
}

/// `SELECT (COUNT(*) AS ?c) … LIMIT`, its aggregate named `name`.
fn counted(text: &str, name: &str) -> Query {
    let mut query = parse(text);
    let Query::Select { pattern, .. } = &mut query else {
        panic!("{text}")
    };
    let GraphPattern::Slice { inner, .. } = pattern else {
        panic!("{text}")
    };
    let GraphPattern::Project { inner, .. } = &mut **inner else {
        panic!("{text}")
    };
    let GraphPattern::Extend {
        inner, expression, ..
    } = &mut **inner
    else {
        panic!("{text}")
    };
    let GraphPattern::Group { aggregates, .. } = &mut **inner else {
        panic!("{text}")
    };
    let name = Variable::new_unchecked(name);
    aggregates[0].0 = name.clone();
    *expression = Expression::Variable(name);
    query
}

fn same(meant: Query, marked: &str, value: &str, run: Query) -> bool {
    let values = Values::from([(MARKER.to_string(), value.to_string())]);
    let meant = canonical(meant, &values, marked).unwrap();
    meant == canonical(run, &Values::new(), "").unwrap()
}

/// The values make the name longer than any that the parser makes up, shorter
/// than any, or give it a character that none has.
#[test]
fn a_marker_in_a_made_up_name_is_not_a_marker() {
    let text =
        |count: &str, n: &str| format!("SELECT (COUNT(*) AS ?c) {{ ?s ?p {n} }} LIMIT {count}");
    let marked = text("9", MARKER);
    for name in MADE_UP {
        for value in ["50", "100000", "-5", "9223372036854775807", "0"] {
            let meant = counted(&marked, name);
            let run = counted(&text("9", value), OTHER);
            assert!(same(meant, &marked, value, run), "{name} {value}");
            // A real change is still seen.
            let meant = counted(&marked, name);
            let run = counted(&text("8", value), OTHER);
            assert!(!same(meant, &marked, value, run), "{name} {value}");
        }
    }
}

/// The routed path writes the marked query anew, so a made-up name stands in the
/// text that is parsed then. It is still not one that the author wrote.
#[test]
fn a_made_up_name_stays_one_in_a_query_that_is_written_anew() {
    let marked = format!("SELECT (COUNT(*) AS ?c) {{ ?s ?p {MARKER} }} LIMIT 9");
    for name in MADE_UP {
        for value in ["100000", "-5"] {
            let meant = parse(&counted(&marked, name).to_string());
            assert!(meant.to_string().contains(name));
            let run = counted(&marked.replace(MARKER, value), OTHER);
            let run = parse(&run.to_string());
            assert!(same(meant, &marked, value, run), "{name} {value}");
        }
    }
}

/// `DESCRIBE <a> ?s <b>` as the routed path writes it: a `*` over names that the
/// parser made up, which sorts them at random.
#[test]
fn the_random_order_of_described_names_is_no_change() {
    let text = |names: [&str; 2], iris: [&str; 2], n: &str| {
        let [a, b] = names;
        let [x, y] = iris;
        format!(
            "DESCRIBE * WHERE {{ SELECT (<{x}> AS ?{a}) ?s (<{y}> AS ?{b}) \
             WHERE {{ ?s ?p {n} }} LIMIT 3 }}"
        )
    };
    let (first, last) = (MADE_UP[0], OTHER);
    let marked = format!("DESCRIBE <urn:a> ?s <urn:b> {{ ?s ?p {MARKER} }} LIMIT 3");
    let iris = ["urn:a", "urn:b"];
    let meant = || parse(&text([first, last], iris, MARKER));
    for names in [[first, last], [last, first]] {
        let run = parse(&text(names, iris, "100000"));
        assert!(same(meant(), &marked, "100000", run));
        let run = parse(&text(names, ["urn:b", "urn:a"], "100000"));
        assert!(!same(meant(), &marked, "100000", run));
    }
}

/// A name that the author wrote is filled, also one that looks made up.
#[test]
fn a_marker_in_a_written_name_is_filled() {
    for name in ["v", "0123456789abcdef", "0123456789abcdef0123456789"] {
        let text = |n: &str| format!("SELECT ?{name}{n} {{ ?{name}{n} ?p _:{name}{n} }}");
        let marked = text(MARKER);
        for value in ["3", "100000"] {
            let run = parse(&text(value));
            assert!(same(parse(&marked), &marked, value, run), "{name} {value}");
        }
    }
}

/// Two blank nodes that the parser made up stay two, whatever the value.
#[test]
fn a_marker_in_a_made_up_blank_node_is_not_a_marker() {
    let marked = format!("SELECT ?p {{ [] ?p {MARKER} . [] ?p {MARKER} }}");
    let blanks = |text: &str, names: [&str; 2]| {
        let mut query = parse(text);
        let Query::Select { pattern, .. } = &mut query else {
            panic!("{text}")
        };
        let GraphPattern::Project { inner, .. } = pattern else {
            panic!("{text}")
        };
        let GraphPattern::Bgp { patterns } = &mut **inner else {
            panic!("{text}")
        };
        for (triple, name) in patterns.iter_mut().zip(names) {
            triple.subject = TermPattern::BlankNode(oxrdf::BlankNode::new_unchecked(name));
        }
        query
    };
    // With the value in the first name, both would be the same one.
    let names = [
        "a70000bcdef0123456789abcdef0123",
        "a123456bcdef0123456789abcdef0123",
    ];
    let value = "123456";
    let run = blanks(&marked.replace(MARKER, value), ["a", "b"]);
    assert!(same(blanks(&marked, names), &marked, value, run));
    let run = blanks(&marked.replace(MARKER, value), ["a", "a"]);
    assert!(!same(blanks(&marked, names), &marked, value, run));
}
