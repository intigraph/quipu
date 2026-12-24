//! Parity and cost of the rule-body join.
//!
//! Parity is checked against an oracle that shares no code with the join: it
//! tries every assignment of term ids to the rule's variables and keeps those
//! that satisfy each atom by set membership.

use std::collections::{BTreeMap, BTreeSet};

use super::ast::{Atom, BodyAtom, Rule, Term};
use super::evaluate::World;
use super::project::{project_rule_body, take_candidates};

type Tuples = BTreeSet<(i64, i64)>;

/// The one interned constant, `<c>`. `<missing>` is never interned.
const C: i64 = 1;

/// `?x` is a variable, `"s"` a string literal, anything else an IRI.
fn term(src: &str) -> Term {
    if let Some(var) = src.strip_prefix('?') {
        Term::Var(var.into())
    } else if let Some(lit) = src.strip_prefix('"') {
        Term::Str(lit.trim_end_matches('"').into())
    } else {
        Term::Iri(src.into())
    }
}

/// `p ?x ?y`
fn atom(src: &str) -> Atom {
    let mut words = src.split_whitespace();
    Atom {
        predicate: words.next().expect("predicate").into(),
        args: words.map(term).collect(),
    }
}

/// `h ?x ?y :- p ?x ?z, q ?z ?y, not r ?x ?y`
fn rule(src: &str) -> Rule {
    let (head, body) = src.split_once(":-").expect("head :- body");
    Rule {
        id: src.into(),
        head: atom(head),
        body: body
            .split(',')
            .map(str::trim)
            .map(|b| match b.strip_prefix("not ") {
                Some(neg) => BodyAtom::Negative(atom(neg)),
                None => BodyAtom::Positive(atom(b)),
            })
            .collect(),
    }
}

fn world(tuples: &[(&str, Tuples)]) -> World {
    World {
        tuples: tuples
            .iter()
            .map(|(p, t)| ((*p).to_string(), t.clone()))
            .collect(),
        attr_ids: BTreeMap::new(),
        const_ids: BTreeMap::from([("c".to_string(), C)]),
    }
}

/// The derived tuples and how many stored tuples the join visited for them.
fn project(rule: &Rule, world: &World) -> (Tuples, usize) {
    let mut out = Tuples::new();
    take_candidates();
    project_rule_body(rule, world, &mut out);
    (out, take_candidates())
}

/// Every head tuple whose body holds under some assignment of `0..domain`.
fn oracle(rule: &Rule, world: &World, domain: i64) -> Tuples {
    let vars = rule.body_vars();
    let value = |t: &Term, row: &[i64]| match t {
        Term::Var(v) => vars.iter().position(|b| b == v).map(|i| row[i]),
        Term::Iri(iri) => world.const_ids.get(iri).copied(),
        Term::Str(_) => None,
    };
    let pair = |a: &Atom, row: &[i64]| Some((value(&a.args[0], row)?, value(&a.args[1], row)?));
    let mut out = Tuples::new();
    let mut row = vec![0; vars.len()];
    loop {
        let holds = rule.body.iter().all(|b| {
            let found = pair(b.atom(), &row).is_some_and(|t| {
                let stored = world.tuples.get(&b.atom().predicate);
                stored.is_some_and(|s| s.contains(&t))
            });
            found == b.is_positive()
        });
        if holds && let Some(t) = pair(&rule.head, &row) {
            out.insert(t);
        }
        // Next assignment, counting in base `domain`.
        let Some(i) = row.iter().position(|&v| v + 1 < domain) else {
            return out;
        };
        row[i] += 1;
        row[..i].fill(0);
    }
}

/// Bodies covering each way an atom column can be constrained.
const SHAPES: &[&str] = &[
    // Shared variables: one column, either column, both, both swapped.
    "h ?x ?y :- p ?x ?z, q ?z ?y",
    "h ?x ?y :- p ?x ?z, q ?y ?z",
    "h ?x ?y :- p ?x ?y, q ?x ?y",
    "h ?x ?y :- p ?x ?y, q ?y ?x",
    "h ?a ?d :- p ?a ?b, p ?b ?c, p ?c ?d",
    "h ?a ?c :- p ?a ?b, q ?b ?c, r ?a ?c",
    // Repeated terms, before and after the variable is bound.
    "h ?x ?x :- p ?x ?x",
    "h ?x ?y :- p ?x ?y, q ?y ?y",
    "h ?x ?y :- p ?x ?x, q ?y ?y",
    "h ?x ?z :- p ?x ?y, p ?x ?y, p ?y ?z",
    "h ?x ?y :- p ?x ?y, not q ?x ?x",
    // Constants, in each column, in the head, and never interned.
    "h ?x c :- p ?x c",
    "h ?x ?y :- p ?x ?y, q ?y c",
    "h ?x ?y :- p ?x ?y, q c ?x",
    "h ?x ?y :- p ?x c, q ?y c",
    "h ?x ?y :- p ?x ?y, q c c",
    "h ?x ?y :- p ?x ?y, q ?x missing",
    "h ?x missing :- p ?x ?y",
    "h ?x ?y :- p ?x ?y, not q ?x missing",
    // No shared variable: a cross join.
    "h ?x ?y :- p ?x ?a, q ?y ?b",
    // Negation on one column, both, a constant, and more than one atom.
    "h ?x ?y :- p ?x ?y, not q ?x ?y",
    "h ?x ?y :- p ?x ?y, not q ?y ?x",
    "h ?x ?y :- p ?x ?y, not q ?x c",
    "h ?x ?y :- p ?x ?z, q ?z ?y, not r ?x ?y, not p ?y ?y",
    "h ?x ?y :- p ?x ?y, not absent ?x ?y",
    "h ?x ?y :- p ?x ?y, not q ?x \"s\"",
    // Rejected by the batch compiler; the projection derives nothing.
    "h ?x ?y :- p ?x ?y, q ?x absent, absent ?x ?y",
    "h ?x ?w :- p ?x ?y",
    "h ?x ?y :- p ?x ?y, q ?x \"s\"",
];

#[test]
fn every_body_shape_matches_brute_force() {
    const DOMAIN: i64 = 4;
    // A fixed linear congruential sequence keeps a failure reproducible.
    let mut seed: u64 = 0x5eed;
    let mut relation = |percent: u64| -> Tuples {
        (0..DOMAIN * DOMAIN)
            .filter(|_| {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                (seed >> 33) % 100 < percent
            })
            .map(|n| (n / DOMAIN, n % DOMAIN))
            .collect()
    };
    let mut derived = BTreeMap::new();
    for round in 0..60 {
        let percent = [10, 35, 70][round % 3];
        let w = world(&[
            ("p", relation(percent)),
            ("q", relation(percent)),
            ("r", relation(percent)),
        ]);
        for src in SHAPES {
            let rule = rule(src);
            let (got, _) = project(&rule, &w);
            assert_eq!(got, oracle(&rule, &w, DOMAIN), "{src}\n{:?}", w.tuples);
            *derived.entry(*src).or_insert(0) += got.len();
        }
    }
    // Agreeing on nothing proves nothing: only these may stay empty.
    let empty: Vec<&str> = SHAPES.iter().copied().filter(|s| derived[s] == 0).collect();
    assert_eq!(
        empty,
        [
            "h ?x ?y :- p ?x ?y, q ?x missing",
            "h ?x missing :- p ?x ?y",
            "h ?x ?y :- p ?x ?y, q ?x absent, absent ?x ?y",
            "h ?x ?w :- p ?x ?y",
            "h ?x ?y :- p ?x ?y, q ?x \"s\"",
        ]
    );
}

#[test]
fn empty_input_derives_nothing_and_an_empty_negation_removes_nothing() {
    let some = Tuples::from([(0, 1), (1, 1), (1, 2)]);
    let join = rule("h ?x ?y :- p ?x ?z, q ?z ?y");
    for w in [
        world(&[]),
        world(&[("p", Tuples::new()), ("q", some.clone())]),
        world(&[("p", some.clone()), ("q", Tuples::new())]),
        world(&[("p", some.clone())]),
    ] {
        assert_eq!(project(&join, &w).0, Tuples::new());
    }

    let negated = rule("h ?x ?y :- p ?x ?y, not q ?x ?y");
    for w in [
        world(&[("p", some.clone())]),
        world(&[("p", some.clone()), ("q", Tuples::new())]),
    ] {
        assert_eq!(project(&negated, &w).0, some);
    }
}

/// Unsafe negation is refused by the batch compiler and derives nothing here.
#[test]
fn negation_over_an_unbound_variable_derives_nothing() {
    let w = world(&[("p", Tuples::from([(0, 1)]))]);
    let unsafe_rule = rule("h ?x ?y :- p ?x ?y, not q ?x ?z");
    assert_eq!(project(&unsafe_rule, &w).0, Tuples::new());
}

/// The join visits the tuples that match, not the ones it has to reject, so
/// the count below grows with the data and the output, never their product.
#[test]
fn candidate_counts_stay_linear_in_input_and_output() {
    // One hub node with `n` edges, `n` typed entities of which one in ten is
    // of class `c`, and an `n`-edge chain.
    let build = |n: i64| {
        let hub: Tuples = (0..n).map(|i| (0, 10 + i)).collect();
        world(&[
            ("chain", (0..n).map(|i| (10 + i, 11 + i)).collect()),
            (
                "half",
                hub.iter().copied().filter(|t| t.1 % 2 == 0).collect(),
            ),
            (
                "type",
                (0..n)
                    .map(|i| (10 + i, if i % 10 == 0 { C } else { 2 }))
                    .collect(),
            ),
            ("hub", hub),
        ])
    };
    for (src, expected) in [
        // One shared variable.
        ("h ?a ?c :- chain ?a ?b, chain ?b ?c", [1_999, 3_999]),
        // Two shared variables on a hub, joined and negated.
        ("h ?x ?y :- hub ?x ?y, half ?x ?y", [1_500, 3_000]),
        ("h ?x ?y :- hub ?x ?y, not half ?x ?y", [1_500, 3_000]),
        // A shared variable and a constant.
        ("h ?x ?y :- hub ?x ?y, type ?y c", [1_100, 2_200]),
        // A cross join: the output itself is the product.
        ("h ?y ?z :- half ?x ?y, type ?z c", [50_500, 201_000]),
    ] {
        let visited = [1_000, 2_000].map(|n| project(&rule(src), &build(n)).1);
        assert_eq!(visited, expected, "{src}");
    }
}
