//! A group with an `rdf:type` pattern costs the same in every pattern order,
//! and answers the same.
use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use oxrdfio::RdfFormat;
use spargebra::Query;
use spargebra::algebra::GraphPattern;
use spargebra::term::TriplePattern;

use super::{FIXED_TERM, count, plan};
use crate::rdf::ingest_rdf_to_graph;
use crate::sparql::triple::{eval_bgp, eval_triple_pattern};
use crate::sparql::{Bindings, GraphScope, TemporalContext, eval_parsed, sparql_parser};
use crate::store::Store;
use crate::types::Value;

const EX: &str = "http://example.org/";
const PREFIXES: &str = "PREFIX ex: <http://example.org/>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#> ";

fn load(store: &mut Store, body: &str, at: &str, graph: i64) -> i64 {
    let ttl = format!("{PREFIXES}{body}");
    ingest_rdf_to_graph(
        store,
        ttl.as_bytes(),
        RdfFormat::Turtle,
        None,
        at,
        None,
        None,
        graph,
    )
    .unwrap()
    .0
}

/// One repository `x` with 40 activities, and `others` activities elsewhere.
fn activities(others: usize) -> Store {
    let mut store = Store::open_in_memory().unwrap();
    let mut ttl = String::from("ex:x ex:name \"x\" . ex:y ex:name \"y\" .\n");
    for i in 0..others + 40 {
        let repo = if i % (others / 40 + 1) == 0 && i / (others / 40 + 1) < 40 {
            "x"
        } else {
            "y"
        };
        writeln!(ttl, "ex:a{i} a ex:Activity ; ex:inRepo ex:{repo} .").unwrap();
    }
    load(&mut store, &ttl, "2026-01-01T00:00:00Z", 0);
    store
}

fn permutations(n: usize) -> Vec<Vec<usize>> {
    if n == 0 {
        return vec![Vec::new()];
    }
    let mut out = Vec::new();
    for shorter in permutations(n - 1) {
        for at in 0..n {
            let mut next = shorter.clone();
            next.insert(at, n - 1);
            out.push(next);
        }
    }
    out
}

fn bgp(text: &str) -> Vec<TriplePattern> {
    fn find(pattern: GraphPattern) -> Vec<TriplePattern> {
        match pattern {
            GraphPattern::Bgp { patterns } => patterns,
            GraphPattern::Project { inner, .. } => find(*inner),
            other => panic!("not a plain group: {other:?}"),
        }
    }
    let query = format!("{PREFIXES}SELECT * WHERE {{ {text} }}");
    let Query::Select { pattern, .. } = sparql_parser().parse_query(&query).unwrap() else {
        panic!("SELECT expected");
    };
    find(pattern)
}

/// `SQLite` instructions spent by `work`: a deterministic count of the rows
/// visited, independent of the clock.
fn instructions<T>(store: &Store, work: impl FnOnce() -> T) -> (T, usize) {
    let ticks = Arc::new(AtomicUsize::new(0));
    let seen = ticks.clone();
    store
        .conn
        .progress_handler(
            1,
            Some(move || {
                seen.fetch_add(1, Ordering::Relaxed);
                false
            }),
        )
        .unwrap();
    let out = work();
    store
        .conn
        .progress_handler(0, None::<fn() -> bool>)
        .unwrap();
    (out, ticks.load(Ordering::Relaxed))
}

const GROUP: [&str; 3] = [
    "?repo ex:name \"x\" .",
    "?a a ex:Activity .",
    "?a ex:inRepo ?repo .",
];

#[test]
fn every_order_reads_one_small_repository_and_not_the_whole_class() {
    let store = activities(2_000);
    let mut costs = Vec::new();
    // The first query on a connection also pays for one-time work, such as
    // compiling cached statements. Whichever order runs first is not dearer.
    let orders = permutations(3);
    for order in std::iter::once(orders[0].clone()).chain(orders) {
        let body: String = order.iter().map(|&i| GROUP[i]).collect();
        let text = format!("{PREFIXES}SELECT ?a WHERE {{ {body} }}");
        let parsed = sparql_parser().parse_query(&text).unwrap();
        // No pattern may produce more rows than the answer has.
        let ctx = TemporalContext {
            materialization_cap: Some(40),
            ..TemporalContext::default()
        };
        let (result, cost) = instructions(&store, || eval_parsed(&store, parsed, &ctx));
        eprintln!(
            "ORDER={order:?} INSTRUCTIONS={cost} OK={:?}",
            result.is_ok()
        );
        costs.push((order, cost, result.map(|r| r.rows().len())));
    }
    for (order, _, rows) in &costs {
        assert_eq!(*rows.as_ref().unwrap(), 40, "order {order:?}");
    }
    let costs = &costs[1..];
    let least = costs.iter().map(|c| c.1).min().unwrap();
    let most = costs.iter().map(|c| c.1).max().unwrap();
    assert!(least > 0, "the instrument must observe work");
    assert!(most <= least * 11 / 10, "{least}..{most} instructions");
}

#[test]
fn cost_does_not_grow_with_the_rest_of_the_class() {
    let cost = |others| {
        let store = activities(others);
        let patterns = bgp(&GROUP.concat());
        let ctx = TemporalContext::default();
        let ((rows, _), cost) = instructions(&store, || {
            eval_bgp(&store, &patterns, &ctx, &Bindings::default()).unwrap()
        });
        assert_eq!(rows.len(), 40);
        cost
    };
    let (small, large) = (cost(500), cost(5_000));
    assert!(large <= small * 11 / 10, "{small} -> {large} instructions");
}

/// xorshift64*: deterministic, dependency-free.
struct Rng(u64);
impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 33) as usize % n
    }
    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.below(from.len())]
    }
}

const NODES: [&str; 6] = ["ex:n0", "ex:n1", "ex:n2", "ex:n3", "ex:n4", "ex:n5"];
const CLASSES: [&str; 4] = ["ex:Top", "ex:Mid", "ex:Leaf", "ex:Other"];
const PREDICATES: [&str; 3] = ["ex:p", "ex:q", "ex:label"];
const LITERALS: [&str; 4] = ["\"u\"", "\"v\"", "1", "1.5e0"];

fn random_facts(rng: &mut Rng) -> String {
    let mut out = String::new();
    for _ in 0..14 {
        writeln!(out, "{} a {} .", rng.pick(&NODES), rng.pick(&CLASSES)).unwrap();
        let object = if rng.below(3) == 0 {
            rng.pick(&LITERALS)
        } else {
            rng.pick(&NODES)
        };
        let (s, p) = (rng.pick(&NODES), rng.pick(&PREDICATES));
        writeln!(out, "{s} {p} {object} .").unwrap();
    }
    out
}

/// ROOT with a class hierarchy, two named graphs, three transactions,
/// re-asserted duplicates and closed facts.
fn random_store(rng: &mut Rng) -> (Store, i64, Vec<i64>) {
    let mut store = Store::open_in_memory().unwrap();
    let hierarchy = "ex:Mid rdfs:subClassOf ex:Top . ex:Leaf rdfs:subClassOf ex:Mid .\n";
    load(&mut store, hierarchy, "2026-01-01T00:00:00Z", 0);
    let mut graphs = Vec::new();
    for name in ["g1", "g2"] {
        graphs.push(store.overlay_create(&format!("{EX}{name}"), 0).unwrap());
    }
    let mut middle = 0;
    for day in 1..=3 {
        for graph in [0, graphs[0], graphs[1]] {
            let at = format!("2026-02-0{day}T00:00:00Z");
            let tx = load(&mut store, &random_facts(rng), &at, graph);
            if day == 2 {
                middle = tx;
            }
        }
        if day == 1 {
            // Close some first-day facts in the third transaction batch.
            store
                .conn
                .execute(
                    "UPDATE facts SET valid_to='2026-02-03T00:00:00Z',
                     retracted_tx=(SELECT MAX(id)+4 FROM transactions)
                     WHERE rowid % 4 = 0 AND tx > 1",
                    [],
                )
                .unwrap();
        }
    }
    // The same triples asserted again must not become second solutions.
    store
        .conn
        .execute_batch(
            "INSERT INTO transactions(id,timestamp) VALUES(9000,'2026-02-04');
             INSERT OR IGNORE INTO facts(e,a,v,g,tx,valid_from,op)
             SELECT DISTINCT e,a,v,g,9000,'2026-02-04',1 FROM facts
             WHERE valid_to IS NULL AND e % 2 = 0;",
        )
        .unwrap();
    (store, middle, graphs)
}

fn random_group(rng: &mut Rng) -> Vec<TriplePattern> {
    // A blank node in a query joins like a variable.
    let vars = ["?x", "?y", "?z", "_:b"];
    let size = 2 + rng.below(3);
    let mut text = String::new();
    for i in 0..size {
        let subject = if rng.below(8) == 0 {
            rng.pick(&NODES)
        } else {
            rng.pick(&vars)
        };
        if i == 0 || rng.below(3) == 0 {
            write!(text, "{subject} a {} . ", rng.pick(&CLASSES)).unwrap();
            continue;
        }
        let predicate = if rng.below(8) == 0 {
            "?r"
        } else {
            rng.pick(&PREDICATES)
        };
        let object = match rng.below(6) {
            0 => rng.pick(&NODES),
            1 => rng.pick(&LITERALS),
            _ => rng.pick(&vars),
        };
        write!(text, "{subject} {predicate} {object} . ").unwrap();
    }
    bgp(&text)
}

fn keys(rows: &[Bindings]) -> Vec<Vec<(String, Vec<u8>)>> {
    let mut out: Vec<Vec<(String, Vec<u8>)>> = rows
        .iter()
        .map(|row| {
            let mut fields: Vec<_> = row
                .iter()
                .map(|(name, value)| (name.clone(), value.term_key()))
                .collect();
            fields.sort();
            fields
        })
        .collect();
    out.sort();
    out
}

/// The nested loop in written order, from the single-pattern evaluator.
fn written_order(
    store: &Store,
    patterns: &[TriplePattern],
    ctx: &TemporalContext,
    seed: &Bindings,
) -> Vec<Bindings> {
    patterns.iter().fold(vec![seed.clone()], |rows, tp| {
        rows.iter()
            .flat_map(|row| eval_triple_pattern(store, tp, row, ctx).unwrap())
            .collect()
    })
}

#[test]
fn random_groups_answer_the_same_in_every_order() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let (mut nonempty, mut moved) = (0, 0);
    for _ in 0..4 {
        let (store, middle, graphs) = random_store(&mut rng);
        let node = Value::Ref(store.lookup(&format!("{EX}n1")).unwrap().unwrap());
        let seeds = [
            Bindings::default(),
            Bindings::from_iter([("x".to_string(), node)]),
            Bindings::from_iter([("y".to_string(), Value::Str("u".into()))]),
        ];
        let scoped = |graph| TemporalContext {
            graph,
            ..TemporalContext::default()
        };
        let contexts = [
            TemporalContext::default(),
            TemporalContext {
                as_of_tx: Some(middle),
                ..TemporalContext::default()
            },
            TemporalContext {
                valid_at: Some("2026-02-02T12:00:00Z".into()),
                ..TemporalContext::default()
            },
            scoped(GraphScope::Named(vec![graphs[0]])),
            scoped(GraphScope::Default(graphs.clone())),
            scoped(GraphScope::AnyNamed {
                var: "g".into(),
                restrict: None,
            }),
        ];
        for _ in 0..12 {
            let group = random_group(&mut rng);
            for ctx in &contexts {
                for seed in &seeds {
                    let expected = keys(&written_order(&store, &group, ctx, seed));
                    nonempty += usize::from(!expected.is_empty());
                    for order in permutations(group.len()) {
                        let patterns: Vec<_> = order.iter().map(|&i| group[i].clone()).collect();
                        let chosen = plan(&store, &patterns, ctx, seed).unwrap();
                        moved += usize::from(!chosen.is_sorted());
                        let (rows, _) = eval_bgp(&store, &patterns, ctx, seed).unwrap();
                        assert_eq!(keys(&rows), expected, "{patterns:?} {ctx:?} {seed:?}");
                    }
                }
            }
        }
    }
    assert!(nonempty > 100, "only {nonempty} groups had solutions");
    assert!(moved > 100, "only {moved} groups were reordered");
}

#[test]
fn the_header_keeps_source_order() {
    let store = activities(200);
    let patterns = bgp("?a a ex:Activity . ?a ex:inRepo ?repo . ?repo ex:name \"x\" .");
    let ctx = TemporalContext::default();
    let seed = Bindings::default();
    assert_eq!(plan(&store, &patterns, &ctx, &seed).unwrap(), vec![2, 1, 0]);
    let (_, header) = eval_bgp(&store, &patterns, &ctx, &seed).unwrap();
    assert_eq!(header, vec!["a", "repo"]);
}

#[test]
fn limit_cap_and_empty_patterns_behave_as_before() {
    let store = activities(200);
    let seed = Bindings::default();
    let full = keys(
        &eval_bgp(
            &store,
            &bgp(&GROUP.concat()),
            &TemporalContext::default(),
            &seed,
        )
        .unwrap()
        .0,
    );
    for order in permutations(3) {
        let patterns = bgp(&order.iter().map(|&i| GROUP[i]).collect::<String>());
        let limited = TemporalContext {
            row_limit: Some(7),
            ..TemporalContext::default()
        };
        let rows = eval_bgp(&store, &patterns, &limited, &seed).unwrap().0;
        assert_eq!(rows.len(), 7);
        assert!(keys(&rows).iter().all(|row| full.contains(row)));

        let capped = TemporalContext {
            materialization_cap: Some(39),
            ..TemporalContext::default()
        };
        assert!(matches!(
            eval_bgp(&store, &patterns, &capped, &seed),
            Err(crate::Error::QueryComplexity { limit: 39 })
        ));
    }
    for empty in ["?a ex:inRepo ex:absent .", "?a a ex:Absent ."] {
        for text in [
            format!("?a a ex:Activity . {empty}"),
            format!("{empty} ?a a ex:Activity ."),
        ] {
            let (rows, header) =
                eval_bgp(&store, &bgp(&text), &TemporalContext::default(), &seed).unwrap();
            assert!(rows.is_empty());
            assert_eq!(header, vec!["a"]);
        }
    }
}

#[test]
fn counts_stop_at_their_limit() {
    let store = activities(6_000);
    let seed = Bindings::default();
    let historical = TemporalContext {
        as_of_tx: Some(i64::MAX),
        ..TemporalContext::default()
    };
    for ctx in [TemporalContext::default(), historical] {
        for text in [
            "?a a ex:Activity .",
            "?a ex:inRepo ex:y .",
            "?a ex:inRepo ?r .",
        ] {
            let tp = &bgp(text)[0];
            let (rows, cost) = instructions(&store, || count(&store, tp, &ctx, &seed, 64).unwrap());
            assert_eq!(rows, None, "{text}");
            assert!(cost < 3_000, "{text}: {cost} instructions");
        }
        let exact = &bgp("?a ex:inRepo ex:x .")[0];
        assert_eq!(count(&store, exact, &ctx, &seed, 64).unwrap(), Some(40));
    }
}

#[test]
fn without_a_count_a_fixed_term_leads_and_a_large_type_waits() {
    // More rows than the largest count, so only the ranks decide.
    let mut store = Store::open_in_memory().unwrap();
    let mut ttl = String::new();
    for i in 0..FIXED_TERM + 5 {
        writeln!(
            ttl,
            "ex:a{i} a ex:Activity ; ex:open true ; ex:inRepo ex:r{i} ."
        )
        .unwrap();
    }
    load(&mut store, &ttl, "2026-01-01T00:00:00Z", 0);
    let ctx = TemporalContext::default();
    let order = |text: &str| plan(&store, &bgp(text), &ctx, &Bindings::default()).unwrap();
    assert_eq!(
        order("?a a ex:Activity . ?a ex:inRepo ?r . ?a ex:open true ."),
        vec![2, 0, 1]
    );
    // The chosen order, once written, is kept.
    assert_eq!(
        order("?a ex:open true . ?a a ex:Activity . ?a ex:inRepo ?r ."),
        vec![0, 1, 2]
    );
}

#[test]
fn a_small_class_does_not_displace_a_fixed_term_on_another_subject() {
    let mut store = Store::open_in_memory().unwrap();
    let mut ttl = String::from("ex:open a ex:Status . ex:shut a ex:Status .\n");
    for i in 0..300 {
        let status = ["open", "shut"][i % 2];
        let project = i % 10;
        writeln!(
            ttl,
            "ex:i{i} ex:project ex:p{project} ; ex:status ex:{status} ."
        )
        .unwrap();
    }
    load(&mut store, &ttl, "2026-01-01T00:00:00Z", 0);
    // Two statuses, thirty items: starting at the class would read all items.
    let patterns = bgp("?s a ex:Status . ?i ex:status ?s . ?i ex:project ex:p1 .");
    let ctx = TemporalContext::default();
    let order = plan(&store, &patterns, &ctx, &Bindings::default()).unwrap();
    assert_eq!(order, vec![2, 1, 0]);
}

#[test]
fn a_literal_object_is_never_scanned_for_as_a_subject() {
    let mut store = activities(2_000);
    let mut ttl = String::new();
    for i in 0..30 {
        writeln!(ttl, "ex:doc ex:about \"topic {i}\" .").unwrap();
    }
    ttl.push_str("ex:doc ex:about ex:a1 .\n");
    load(&mut store, &ttl, "2026-01-02T00:00:00Z", 0);
    let patterns = bgp("?x a ex:Activity . ex:doc ex:about ?x .");
    let ctx = TemporalContext::default();
    let ((rows, _), cost) = instructions(&store, || {
        eval_bgp(&store, &patterns, &ctx, &Bindings::default()).unwrap()
    });
    assert_eq!(rows.len(), 1);
    assert!(cost < 10_000, "{cost} instructions");
}

#[test]
fn a_pushed_down_string_filter_keeps_the_written_order() {
    let store = activities(200);
    let patterns = bgp("?a a ex:Activity . ?a ex:inRepo ?repo . ?repo ex:name ?name .");
    let seed = Bindings::default();
    let plain = TemporalContext::default();
    assert_ne!(plan(&store, &patterns, &plain, &seed).unwrap(), [0, 1, 2]);
    let text = format!(
        "{PREFIXES}SELECT ?a WHERE {{ ?a a ex:Activity . ?a ex:inRepo ?repo .
         ?repo ex:name ?name . FILTER(CONTAINS(?name, \"x\")) }}"
    );
    let Query::Select { pattern, .. } = sparql_parser().parse_query(&text).unwrap() else {
        panic!("SELECT expected");
    };
    let GraphPattern::Project { inner, .. } = pattern else {
        panic!("projection expected");
    };
    let GraphPattern::Filter { expr, .. } = *inner else {
        panic!("filter expected");
    };
    let narrow = crate::sparql::string_pushdown::graph_narrow(&expr, "name").unwrap();
    let narrowed = TemporalContext {
        string_narrows: Some(Arc::new(vec![narrow])),
        ..TemporalContext::default()
    };
    assert_eq!(
        plan(&store, &patterns, &narrowed, &seed).unwrap(),
        [0, 1, 2]
    );
    let rows = crate::sparql::query(&store, &text).unwrap();
    assert_eq!(rows.rows().len(), 40);
}

#[test]
fn a_blank_node_joins_its_type_in_every_order() {
    let mut store = activities(200);
    // Two repositories, so the type runs first and only one of them joins.
    let types = "ex:x a ex:Repo . ex:z a ex:Repo .";
    load(&mut store, types, "2026-01-02T00:00:00Z", 0);
    for text in [
        "_:r a ex:Repo . ?a ex:inRepo _:r .",
        "?a ex:inRepo _:r . _:r a ex:Repo .",
    ] {
        let ctx = TemporalContext::default();
        let (rows, _) = eval_bgp(&store, &bgp(text), &ctx, &Bindings::default()).unwrap();
        assert_eq!(rows.len(), 40, "{text}");
    }
}
