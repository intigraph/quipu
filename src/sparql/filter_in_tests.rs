//! `FILTER(?v IN (<a>, <b>))` answers exactly as the plan it replaces, and
//! reads only the rows of the listed terms.
use std::cell::Cell;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use oxrdfio::RdfFormat;

use crate::Store;
use crate::rdf::ingest_rdf_to_graph;
use crate::sparql::{TemporalContext, eval_parsed, query, query_temporal, sparql_parser};

const AT: &str = "2026-01-01T00:00:00Z";
const PREFIX: &str = "PREFIX e: <http://example.org/> ";
const CENSUS: &str = "SELECT ?g (COUNT(?s) AS ?n) WHERE { GRAPH ?g { ?s a ?t . \
                      FILTER(?t IN (e:Handoff, e:Directive)) } } GROUP BY ?g";

thread_local! {
    static DISABLED: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn disabled() -> bool {
    DISABLED.with(Cell::get)
}

fn without_lookups<T>(run: impl FnOnce() -> T) -> T {
    struct Restore;
    impl Drop for Restore {
        fn drop(&mut self) {
            DISABLED.set(false);
        }
    }
    let _restore = Restore;
    DISABLED.set(true);
    run()
}

fn load(store: &mut Store, graph: &str, turtle: &str) {
    let id = if graph.is_empty() {
        0
    } else {
        store
            .graph_create(&format!("http://example.org/{graph}"))
            .unwrap()
    };
    let text = format!("@prefix e: <http://example.org/> .\n{turtle}");
    ingest_rdf_to_graph(
        store,
        text.as_bytes(),
        RdfFormat::Turtle,
        None,
        AT,
        None,
        None,
        id,
    )
    .unwrap();
}

/// Mixed terms, a doubly typed node, and one node typed in two graphs.
const SMALL: &str = "e:h1 a e:Handoff ; e:by e:r ; e:size 1 .
    e:both a e:Handoff, e:Directive ; e:by e:r ; e:size 1.0 .
    e:d1 a e:Directive ; e:by e:q ; e:size \"1\" .
    e:sub a e:SubHandoff ; e:by e:r .
    e:odd e:kind e:Handoff, \"http://example.org/Handoff\", 1, 1.0, \"x\"@en .
    [] a e:Directive .
    e:Handoff e:by e:r .";

fn fixture() -> Store {
    let mut store = Store::open_in_memory().unwrap();
    load(&mut store, "", SMALL);
    load(
        &mut store,
        "",
        "e:SubHandoff <http://www.w3.org/2000/01/rdf-schema#subClassOf> e:Handoff .",
    );
    load(&mut store, "g1", SMALL);
    load(&mut store, "g2", "e:h1 a e:Handoff . e:o a e:Other .");
    load(&mut store, "g3", "e:o a e:Other . e:g3 a e:Directive .");
    load(&mut store, "empty", "");
    store
}

/// Rows as sorted text, so bags compare without an ORDER BY.
fn bag(store: &Store, text: &str, ctx: &TemporalContext) -> (Vec<String>, Vec<String>) {
    let result = query_temporal(store, &format!("{PREFIX}{text}"), ctx).unwrap();
    let mut rows: Vec<String> = result
        .rows()
        .iter()
        .map(|row| {
            let mut cells: Vec<_> = row.iter().map(|(k, v)| format!("{k}={v:?}")).collect();
            cells.sort();
            cells.join(" ")
        })
        .collect();
    rows.sort();
    (result.variables().to_vec(), rows)
}

fn same(store: &Store, text: &str, ctx: &TemporalContext) -> usize {
    let new = bag(store, text, ctx);
    let old = without_lookups(|| bag(store, text, ctx));
    assert_eq!(new, old, "{text}");
    new.1.len()
}

const SHAPES: &[&str] = &[
    CENSUS,
    "SELECT * { ?s a ?t FILTER(?t IN (e:Handoff, e:Directive)) }",
    "SELECT * { ?s a ?t FILTER(?t IN (e:Handoff, e:Handoff)) }",
    "SELECT * { ?s a ?t FILTER(?t IN (e:Handoff, e:Absent)) }",
    "SELECT * { ?s a ?t FILTER(?t IN (e:Absent)) }",
    "SELECT * { ?s a ?t FILTER(?t IN ()) }",
    "SELECT * { ?s a ?t FILTER(?t NOT IN (e:Handoff, e:Directive)) }",
    "SELECT * { ?s a ?t FILTER(?t IN (e:Handoff) || ?t = e:Other) }",
    "SELECT * { ?s a ?t FILTER(?t IN (e:Handoff, e:Directive) && ?s != e:both) }",
    "SELECT * { ?s a ?t FILTER(?s != e:both && ?t IN (e:Handoff, e:Directive)) }",
    "SELECT * { ?s a ?t FILTER(?s IN (e:both, e:h1) && ?t IN (e:Handoff, e:Directive)) }",
    "SELECT * { ?s ?p ?o FILTER(?p IN (e:by, e:size)) }",
    "SELECT * { ?s ?p ?o FILTER(?s IN (e:h1, e:odd)) }",
    "SELECT * { ?s e:kind ?o FILTER(?o IN (e:Handoff)) }",
    "SELECT * { ?s e:kind ?o FILTER(?o IN (e:Handoff, 1)) }",
    "SELECT * { ?s e:size ?o FILTER(?o IN (1)) }",
    "SELECT * { ?s a ?t . ?s e:by ?r FILTER(?t IN (e:Handoff, e:Directive)) }",
    "SELECT * { ?s a ?t . ?s e:by e:r FILTER(?t IN (e:Handoff, e:Directive)) }",
    "SELECT * { ?s e:by e:r . ?s a ?t FILTER(?t IN (e:Handoff, e:Directive)) }",
    "SELECT * { ?s a ?s FILTER(?s IN (e:Handoff)) }",
    "SELECT ?t { [] a ?t FILTER(?t IN (e:Handoff, e:Directive)) }",
    "SELECT * { ?s a ?t FILTER(?unbound IN (e:Handoff)) }",
    "SELECT * { GRAPH e:g1 { ?s a ?t FILTER(?t IN (e:Handoff, e:Directive)) } }",
    "SELECT * { GRAPH e:g1 { ?s a ?t } FILTER(?t IN (e:Handoff, e:Directive)) }",
    "SELECT * { GRAPH ?g { ?s a ?t } FILTER(?t IN (e:Handoff, e:Directive)) }",
    "SELECT * { GRAPH ?g { ?s a ?t } FILTER(?g IN (e:g1, e:g2)) }",
    "SELECT * { GRAPH ?g { ?g a ?t } FILTER(?g IN (e:g3)) }",
    "SELECT * { GRAPH ?g { ?s a ?t FILTER(?t IN (e:Absent)) } }",
    "SELECT * FROM e:g1 FROM e:g2 { ?s a ?t FILTER(?t IN (e:Handoff, e:Directive)) }",
    "SELECT * FROM NAMED e:g2 { GRAPH ?g { ?s a ?t FILTER(?t IN (e:Handoff)) } }",
    "SELECT * { ?s a ?t OPTIONAL { ?s e:by ?r } FILTER(?t IN (e:Handoff)) }",
    "SELECT * { ?s e:by e:r FILTER EXISTS { ?s a ?t FILTER(?t IN (e:Handoff, e:Directive)) } }",
    "SELECT (COUNT(*) AS ?n) { ?s a ?t FILTER(?t IN (e:Handoff, e:Directive)) }",
    "SELECT (COUNT(DISTINCT ?s) AS ?n) { ?s a ?t FILTER(?t IN (e:Handoff, e:Directive)) }",
    "SELECT ?t (COUNT(*) AS ?n) { ?s a ?t FILTER(?t IN (e:Handoff, e:Directive)) } GROUP BY ?t",
    "SELECT ?t (SAMPLE(?s) AS ?x) { GRAPH e:g2 { ?s a ?t FILTER(?t IN (e:Handoff)) } } GROUP BY ?t",
    "SELECT ?s ?t { ?s a ?t FILTER(?t IN (e:Handoff, e:Directive)) } ORDER BY ?t ?s LIMIT 3",
];

#[test]
fn every_shape_answers_as_the_ordinary_plan() {
    let store = fixture();
    for text in SHAPES {
        same(&store, text, &TemporalContext::default());
    }
}

#[test]
fn as_of_reads_and_entailment_keep_their_answers() {
    let mut store = fixture();
    let tx = store
        .conn
        .query_row("SELECT max(tx) FROM facts", [], |r| r.get(0))
        .unwrap();
    load(&mut store, "g1", "e:later a e:Handoff .");
    for ctx in [
        TemporalContext {
            as_of_tx: Some(tx),
            ..Default::default()
        },
        TemporalContext {
            valid_at: Some("2026-06-01T00:00:00Z".into()),
            ..Default::default()
        },
        TemporalContext {
            entails_rdfs: true,
            ..Default::default()
        },
    ] {
        for text in SHAPES {
            same(&store, text, &ctx);
        }
    }
}

#[test]
fn duplicates_graphs_and_term_equality_give_the_specified_answers() {
    let store = fixture();
    let n = |text: &str| same(&store, text, &TemporalContext::default());
    // h1, both, both, d1 and the blank node: a listed twice counts once, a
    // node with both types counts twice, and no subclass is inferred.
    assert_eq!(
        n("SELECT * { ?s a ?t FILTER(?t IN (e:Handoff, e:Directive, e:Handoff)) }"),
        5
    );
    // The string that spells the IRI is not the IRI.
    assert_eq!(n("SELECT * { ?s e:kind ?o FILTER(?o IN (e:Handoff)) }"), 1);
    // `=` compares numbers by value, so a list with a literal is not a lookup.
    assert_eq!(
        n("SELECT * { ?s e:size ?o FILTER(?o IN (e:Handoff, 1)) }"),
        2
    );
    let ctx = TemporalContext::default();
    let (_, rows) = bag(&store, CENSUS, &ctx);
    assert_eq!(rows.len(), 3, "g1, g2 and g3 only: {rows:?}");
    for count in ["n=Int(5)", "n=Int(1)"] {
        assert!(rows.iter().any(|r| r.contains(count)), "{rows:?}");
    }
}

#[test]
fn an_earlier_hard_error_still_fails_the_query() {
    let store = fixture();
    let run = |filter: &str| {
        query(
            &store,
            &format!("{PREFIX}SELECT * {{ ?s a ?t FILTER({filter}) }}"),
        )
    };
    // No row has type e:Absent, so a lookup alone would never evaluate REGEX.
    let first = "REGEX(STR(?s), \"[\") && ?t IN (e:Absent)";
    assert!(run(first).is_err());
    assert!(without_lookups(|| run(first)).is_err());
    // After a false IN, `&&` never reaches the invalid pattern.
    let last = "?t IN (e:Absent) && REGEX(STR(?s), \"[\")";
    assert!(run(last).unwrap().rows().is_empty());
    assert!(without_lookups(|| run(last)).unwrap().rows().is_empty());
}

#[test]
fn a_composed_store_keeps_one_identity_per_iri() {
    use crate::store::attach::Attachment;
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name);
    drop({
        let mut source = Store::open(path("source.db").to_str().unwrap()).unwrap();
        load(&mut source, "g1", SMALL);
        load(&mut source, "layered", "e:x a e:Handoff .");
        source
    });
    crate::store::respace::respace_file(&path("source.db"), &path("layer.db"), 19).unwrap();
    drop({
        // The local store knows both classes under other ids.
        let mut main = Store::open(path("main.db").to_str().unwrap()).unwrap();
        load(
            &mut main,
            "local",
            "e:l a e:Handoff, e:Directive ; e:by e:r .",
        );
        main
    });
    let layer = Attachment::read_only("layer", path("layer.db").to_str().unwrap());
    let store = Store::open_with_attachments(path("main.db").to_str().unwrap(), &[layer]).unwrap();
    let ctx = TemporalContext::default();
    for text in SHAPES {
        same(&store, text, &ctx);
    }
    let all = "SELECT * { GRAPH ?g { ?s a ?t FILTER(?t IN (e:Handoff, e:Directive)) } }";
    // Handoff: h1, both, x, l. Directive: both, d1, the blank node, l.
    assert_eq!(same(&store, all, &ctx), 8);
}

#[test]
fn a_long_list_keeps_one_scan() {
    let store = fixture();
    let list: Vec<String> = (0..=super::MAX_CONSTANTS)
        .map(|i| format!("e:T{i}"))
        .chain(["e:Handoff".into()])
        .collect();
    let text = format!("SELECT * {{ ?s a ?t FILTER(?t IN ({})) }}", list.join(","));
    assert_eq!(same(&store, &text, &TemporalContext::default()), 2);
}

/// SQLite VM instructions spent on `text`, its row count and wall time.
/// `eval_parsed` is called directly: the public entry installs its own handler.
fn cost(store: &Store, text: &str) -> (usize, usize, std::time::Duration) {
    let run = || {
        let parsed = sparql_parser()
            .parse_query(&format!("{PREFIX}{text}"))
            .unwrap();
        eval_parsed(store, parsed, &TemporalContext::default())
            .unwrap()
            .rows()
            .len()
    };
    let started = std::time::Instant::now();
    let rows = run();
    let elapsed = started.elapsed();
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
    run();
    store
        .conn
        .progress_handler(0, None::<fn() -> bool>)
        .unwrap();
    (ticks.load(Ordering::Relaxed), rows, elapsed)
}

/// `graphs` graphs, each with `other` unrelated typed nodes and `hits` of each
/// listed class.
fn census(graphs: usize, other: usize, hits: usize) -> Store {
    let mut store = Store::open_in_memory().unwrap();
    for g in 0..graphs {
        let mut turtle = String::new();
        for i in 0..other {
            turtle.push_str(&format!("e:o{g}_{i} a e:Other{} .\n", i % 20));
        }
        for i in 0..hits {
            turtle.push_str(&format!(
                "e:h{g}_{i} a e:Handoff . e:d{g}_{i} a e:Directive .\n"
            ));
        }
        load(&mut store, &format!("c{g}"), &turtle);
    }
    store
}

#[test]
fn grouped_rows_share_one_budget_across_in_lookups() {
    let mut store = census(4, 0, 1);
    let outside = "SELECT ?g (COUNT(?s) AS ?n) WHERE { GRAPH ?g { ?s a ?t } \
                   FILTER(?t IN (e:Handoff, e:Directive)) } GROUP BY ?g";
    for placement in [outside, CENSUS] {
        let text = format!("{PREFIX}{placement}");
        store.search_config_mut().max_join_rows = 6;
        assert!(matches!(
            query(&store, &text),
            Err(crate::Error::QueryComplexity { limit: 6 })
        ));
        for limit in [8, 0] {
            store.search_config_mut().max_join_rows = limit;
            let result = query(&store, &text).unwrap();
            assert_eq!(result.rows().len(), 4);
            for row in result.rows() {
                assert_eq!(row["n"], crate::Value::Int(2));
            }
        }
    }
}

#[test]
fn unrelated_types_and_other_graphs_are_not_read() {
    let store = census(30, 100, 2);
    let (steps, rows, _) = cost(&store, CENSUS);
    let (old_steps, old_rows, _) = without_lookups(|| cost(&store, CENSUS));
    assert_eq!((rows, old_rows), (30, 30));
    assert!(steps * 10 < old_steps, "{steps} against {old_steps}");
    // Growing only what the filter rejects must not grow the lookups.
    let (wider, _, _) = cost(&census(30, 400, 2), CENSUS);
    assert!(wider < steps * 11 / 10, "{wider} against {steps}");
    // Twice the graphs with the same hits per graph is twice the work, not four
    // times: a lookup must not revisit the listed rows of every other graph.
    let (small, _, _) = cost(&census(20, 0, 40), CENSUS);
    let (double, _, _) = cost(&census(40, 0, 40), CENSUS);
    assert!(double < small * 5 / 2, "{double} against {small}");
}

/// Evidence, not a gate: `cargo test --lib -- --ignored --nocapture census_cost`.
#[test]
#[ignore = "timing evidence; run by hand"]
fn census_cost() {
    for (graphs, other, hits) in [(100, 200, 2), (200, 500, 5)] {
        let store = census(graphs, other, hits);
        let types = graphs * (other + 2 * hits);
        let (old, _, old_time) = without_lookups(|| cost(&store, CENSUS));
        let (new, rows, new_time) = cost(&store, CENSUS);
        println!(
            "CENSUS graphs={graphs} type_rows={types} listed={} groups={rows} \
             before: steps={old} {old_time:?} after: steps={new} {new_time:?}",
            graphs * 2 * hits
        );
        // The scan again, under a deadline it cannot meet: refused early.
        let limit = u64::try_from(old_time.as_millis()).unwrap() / 2;
        let ctx = TemporalContext {
            deadline: Some(crate::time::Deadline::after_millis(limit)),
            ..Default::default()
        };
        let error = without_lookups(|| query_temporal(&store, &format!("{PREFIX}{CENSUS}"), &ctx))
            .unwrap_err();
        println!("OVERRUN limit={limit}ms: {error}");
    }
}

/// Main may intern an IRI after this connection built its alias table, while a
/// layer already holds rows under its own id. The lookups must not then read
/// the main id only.
#[test]
fn a_layer_term_that_main_interns_after_opening_keeps_its_rows() {
    use crate::store::attach::Attachment;
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name).to_str().unwrap().to_string();
    drop({
        let mut source = Store::open(&path("source.db")).unwrap();
        load(
            &mut source,
            "layered",
            "e:x a e:Late . e:y a e:Late ; e:by e:r .",
        );
        source
    });
    crate::store::respace::respace_file(
        &dir.path().join("source.db"),
        &dir.path().join("layer.db"),
        19,
    )
    .unwrap();
    drop({
        let mut main = Store::open(&path("main.db")).unwrap();
        load(&mut main, "local", "e:l a e:Handoff .");
        main
    });
    let open = || {
        let layer = Attachment::read_only("layer", &path("layer.db"));
        Store::open_with_attachments(&path("main.db"), &[layer]).unwrap()
    };
    let late = "http://example.org/Late";
    let ctx = TemporalContext::default();
    let queries = [
        "SELECT * { GRAPH ?g { ?s a ?t FILTER(?t IN (e:Late)) } }",
        "SELECT * { GRAPH ?g { ?s a ?t FILTER(?t IN (e:Late, e:Handoff)) } }",
        "SELECT * { GRAPH ?g { ?s a ?t } FILTER(?t IN (e:Late)) }",
        "SELECT ?g (COUNT(?s) AS ?n) { GRAPH ?g { ?s a ?t FILTER(?t IN (e:Late)) } } GROUP BY ?g",
    ];

    let store = open();
    assert_eq!(store.lookup(late).unwrap(), None, "only the layer has it");
    for text in queries {
        same(&store, text, &ctx);
    }
    // Another connection writes, as the server's writer does.
    drop({
        let mut writer = Store::open(&path("main.db")).unwrap();
        load(&mut writer, "local", "e:m a e:Late .");
        writer
    });
    assert_eq!(store.lookup_all(late).unwrap().len(), 2);
    let count = |store: &Store| queries.map(|text| same(store, text, &ctx));
    let before_reopen = count(&store);
    drop(store);
    assert_eq!(before_reopen, [3, 4, 3, 2]);
    assert_eq!(count(&open()), before_reopen, "reopening changes nothing");
}
