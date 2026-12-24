//! An IRI has one id in a query, wherever and whenever it was interned.
//!
//! The alias table is built when the store opens. Main may learn a layer's IRI
//! after that, and two layers may share an IRI main never learns. A bound value
//! and the rows of a scan must still agree on the id, or the join drops rows
//! without an error.
use super::*;
use std::cell::Cell;

struct Layered {
    dir: tempfile::TempDir,
}

impl Layered {
    /// `one` and `two` are layers. Main knows neither `ex:Late` nor `ex:Twin`.
    fn new(main: &str, one: &str, two: &str) -> Self {
        let layered = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        layered.write("main.db", "live", main);
        layered.write("raw1.db", "cold", one);
        layered.write("raw2.db", "ice", two);
        for (raw, layer, space) in [("raw1.db", "one.db", 4), ("raw2.db", "two.db", 5)] {
            crate::store::respace::respace_file(
                &layered.dir.path().join(raw),
                &layered.dir.path().join(layer),
                space,
            )
            .unwrap();
        }
        layered
    }

    fn path(&self, name: &str) -> String {
        self.dir.path().join(name).to_str().unwrap().to_string()
    }

    /// Write through a connection of its own, as another process would.
    fn write(&self, file: &str, graph: &str, triples: &str) {
        let mut store = Store::open(&self.path(file)).unwrap();
        let graph = store
            .graph_create(&format!("http://example.org/{graph}"))
            .unwrap();
        seed(&mut store, graph, triples);
    }

    /// `subjects` nodes of one class, in one transaction.
    fn write_many(&self, file: &str, graph: &str, subjects: usize) {
        let mut store = Store::open(&self.path(file)).unwrap();
        let graph = store
            .graph_create(&format!("http://example.org/{graph}"))
            .unwrap();
        // One commit for all the terms, not one each.
        store.conn.execute_batch("BEGIN").unwrap();
        let attribute = store.intern(crate::namespace::RDF_TYPE).unwrap();
        let class = store.intern("http://example.org/Late").unwrap();
        let data: Vec<crate::Datum> = (0..subjects)
            .map(|n| crate::Datum {
                entity: store
                    .intern(&format!("http://example.org/{file}/{n}"))
                    .unwrap(),
                attribute,
                value: crate::Value::Ref(class),
                valid_from: TS.into(),
                valid_to: None,
                op: crate::Op::Assert,
            })
            .collect();
        store.conn.execute_batch("COMMIT").unwrap();
        store
            .transact_to_graph(&data, TS, None, None, graph)
            .unwrap();
    }

    fn open(&self) -> Store {
        Store::open_with_attachments(
            &self.path("main.db"),
            &[
                Attachment::read_only("one", &self.path("one.db")),
                Attachment::read_only("two", &self.path("two.db")),
            ],
        )
        .unwrap()
    }
}

/// Every query, on the store that was open all along and on a fresh one.
fn check(open: &Store, reopened: &Store, cases: &[(&str, usize)]) {
    let wrong: Vec<String> = cases
        .iter()
        .filter_map(|(query, want)| {
            let (got, fresh) = (rows(open, query), rows(reopened, query));
            (got.len() != *want || got != fresh)
                .then(|| format!("{query}\n  want {want}\n  open {got:?}\n  reopened {fresh:?}"))
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn bound_terms_find_layer_rows_when_main_learns_the_iri_after_opening() {
    let layered = Layered::new(
        "ex:m ex:id \"m\" .",
        "ex:l1 a ex:Late . ex:l2 a ex:Late . ex:l1 ex:lateLink ex:l2 .",
        "ex:other ex:id \"other\" .",
    );
    let open = layered.open();
    assert_eq!(open.lookup("http://example.org/Late").unwrap(), None);
    let layer_rows = "SELECT ?s { VALUES ?t { ex:Late } GRAPH ?g { ?s a ?t } }";
    assert_eq!(rows(&open, layer_rows).len(), 2, "before main learns it");

    layered.write(
        "main.db",
        "live",
        "ex:new a ex:Late . ex:want ex:type ex:Late ; ex:link ex:lateLink ; ex:node ex:l1 .",
    );
    let cases = [
        // The constant in the pattern was always right; it is the control.
        ("SELECT ?s { GRAPH ?g { ?s a ex:Late } }", 3),
        (layer_rows, 3),
        (
            "SELECT ?s ?g { VALUES ?t { ex:Late } GRAPH ?g { ?s a ?t } }",
            3,
        ),
        (
            "SELECT ?s { GRAPH ?g { ?s a ?t } VALUES ?t { ex:Late } }",
            3,
        ),
        (
            "SELECT ?s { VALUES ?t { ex:Late } GRAPH ex:cold { ?s a ?t } }",
            2,
        ),
        (
            "SELECT ?s { GRAPH ex:live { ex:want ex:type ?t } GRAPH ?g { ?s a ?t } }",
            3,
        ),
        (
            "SELECT ?s { GRAPH ?g { ?s a ?t } GRAPH ex:live { ex:want ex:type ?t } }",
            3,
        ),
        (
            "SELECT ?s { GRAPH ex:live { ex:want ex:type ?t } OPTIONAL { GRAPH ?g { ?s a ?t } } }",
            3,
        ),
        (
            "SELECT ?s { VALUES ?t { ex:Late } OPTIONAL { GRAPH ex:cold { ?s a ?t } } }",
            2,
        ),
        // A bound predicate, and one node as object here and subject there.
        (
            "SELECT ?s ?o { VALUES ?p { ex:lateLink } GRAPH ?g { ?s ?p ?o } }",
            1,
        ),
        (
            "SELECT ?o { GRAPH ex:live { ex:want ex:link ?p } GRAPH ?g { ?s ?p ?o } }",
            1,
        ),
        (
            "SELECT ?t { GRAPH ex:live { ex:want ex:node ?s } GRAPH ex:cold { ?s a ?t } }",
            1,
        ),
        (
            "SELECT ?n { GRAPH ex:cold { ?s a ?t } GRAPH ex:live { ?n ex:node ?s } }",
            1,
        ),
        // One term, so one row, group and count.
        ("SELECT DISTINCT ?t { GRAPH ?g { ?s a ?t } }", 1),
        (
            "SELECT ?t (COUNT(?s) AS ?n) { GRAPH ?g { ?s a ?t } } GROUP BY ?t",
            1,
        ),
        (
            "SELECT (COUNT(?s) AS ?n) { VALUES ?t { ex:Late } GRAPH ?g { ?s a ?t } }",
            1,
        ),
        (
            "SELECT ?w { GRAPH ex:live { ?w ex:type ?t } FILTER EXISTS { GRAPH ex:cold { ?s a ?t } } }",
            1,
        ),
        (
            "SELECT ?w { GRAPH ex:live { ?w ex:type ?t } MINUS { GRAPH ex:cold { ?s a ?t } } }",
            0,
        ),
    ];
    check(&open, &layered.open(), &cases);
}

#[test]
fn bound_terms_find_both_layers_when_main_does_not_know_the_iri() {
    let layered = Layered::new(
        "ex:m ex:id \"m\" .",
        "ex:l1 a ex:Twin . ex:l2 a ex:Twin . ex:want ex:type ex:Twin .",
        "ex:t1 a ex:Twin . ex:wish ex:type ex:Twin .",
    );
    let cases = [
        ("SELECT ?s { GRAPH ?g { ?s a ex:Twin } }", 3),
        (
            "SELECT ?s { VALUES ?t { ex:Twin } GRAPH ?g { ?s a ?t } }",
            3,
        ),
        (
            "SELECT ?s { VALUES ?t { ex:Twin } GRAPH ex:ice { ?s a ?t } }",
            1,
        ),
        // The bound id comes from the first layer, then from the second.
        (
            "SELECT ?s { GRAPH ex:cold { ex:want ex:type ?t } GRAPH ?g { ?s a ?t } }",
            3,
        ),
        (
            "SELECT ?s { GRAPH ex:ice { ex:wish ex:type ?t } GRAPH ?g { ?s a ?t } }",
            3,
        ),
        (
            "SELECT ?s { GRAPH ex:ice { ex:wish ex:type ?t } OPTIONAL { GRAPH ex:cold { ?s a ?t } } }",
            2,
        ),
        ("SELECT DISTINCT ?t { GRAPH ?g { ?s a ?t } }", 1),
    ];
    let open = layered.open();
    check(&open, &layered.open(), &cases);

    // The same terms once main has learned the IRI, on the store still open.
    layered.write("main.db", "live", "ex:new a ex:Twin .");
    let cases = cases.map(|(query, want)| {
        let ranges_main = query.contains("GRAPH ?g") && !query.contains("DISTINCT");
        (query, want + usize::from(ranges_main))
    });
    check(&open, &layered.open(), &cases);
}

thread_local! {
    static TERM_READS: Cell<usize> = const { Cell::new(0) };
}

/// Statements SQLite ran against a dictionary while `run` was running.
fn term_reads<T>(store: &Store, run: impl FnOnce() -> T) -> (T, usize) {
    use rusqlite::trace::{TraceEvent, TraceEventCodes};
    TERM_READS.set(0);
    store.conn.trace_v2(
        TraceEventCodes::SQLITE_TRACE_STMT,
        Some(|event| {
            if let TraceEvent::Stmt(_, sql) = event
                && sql.contains("terms")
                && !sql.contains("facts")
            {
                TERM_READS.set(TERM_READS.get() + 1);
            }
        }),
    );
    let output = run();
    store.conn.trace_v2(TraceEventCodes::empty(), None);
    (output, TERM_READS.get())
}

/// Work, not time: the lookups that keep ids current are paid once per term of
/// a layer, replace the ones binding did before, and are not paid for main.
#[test]
fn a_scan_asks_the_dictionaries_at_most_once_per_layer_term() {
    const SUBJECTS: usize = 10_000;
    /// The fixed cost of planning a query and naming its graphs.
    const FIXED: usize = 60;
    let layered = Layered::new(
        "ex:m ex:id \"m\" .",
        "ex:l ex:id \"l\" .",
        "ex:o a ex:Other .",
    );
    layered.write_many("main.db", "live", SUBJECTS);
    // Written after the layer took its term space, as a live layer would be.
    layered.write_many("one.db", "cold", SUBJECTS);
    let store = layered.open();
    // The first run also fills the term cache, which is not this scan's cost:
    // it resolves each id of main once, by two statements.
    let mut report = Vec::new();
    for (query, first_most, again_most) in [
        (
            "SELECT ?s ?t { GRAPH ex:cold { ?s a ?t } }",
            SUBJECTS,
            SUBJECTS,
        ),
        (
            "SELECT ?s ?p ?t { GRAPH ex:cold { ?s ?p ?t } }",
            SUBJECTS,
            SUBJECTS,
        ),
        // `ex:ice` keeps the layers in scope; the 10,000 rows are main's.
        (
            "SELECT ?s ?t { { GRAPH ex:live { ?s a ?t } } UNION { GRAPH ex:ice { ?s a ?t } } }",
            2 * SUBJECTS,
            0,
        ),
    ] {
        let text = format!("{PREFIX}{query}");
        let run = || query_temporal(&store, &text, &TemporalContext::default()).unwrap();
        let (result, first) = term_reads(&store, run);
        let (_, again) = term_reads(&store, run);
        assert!(result.rows().len() >= SUBJECTS, "{query}");
        let within = first <= first_most + FIXED && again <= again_most + FIXED;
        report.push((query, first, again, within));
    }
    assert!(
        report.iter().all(|r| r.3),
        "(query, first run, second run, within bounds) {report:#?}"
    );
}
