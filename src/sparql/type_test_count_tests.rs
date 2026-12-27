//! A type test next to a sparser pattern on the same subject is evaluated for
//! many rows at once, not once per row of the sparser pattern.
//!
//! The tests count statements, so they do not depend on the clock.

use std::cell::Cell;
use std::fmt::Write as _;

use oxrdfio::RdfFormat;
use rusqlite::trace::{TraceEvent, TraceEventCodes};

use super::type_step::BATCH;
use crate::rdf::ingest_rdf;
use crate::sparql::query;
use crate::store::Store;

thread_local! {
    static TYPE_SCANS: Cell<usize> = const { Cell::new(0) };
    static HIERARCHY_READS: Cell<usize> = const { Cell::new(0) };
}

#[allow(
    clippy::needless_pass_by_value,
    reason = "the rusqlite trace callback takes the event by value"
)]
fn count_statements(event: TraceEvent<'_>) {
    let TraceEvent::Stmt(_, sql) = event else {
        return;
    };
    // One evaluation of a type pattern: for one row, or for a batch of rows.
    if sql.starts_with("SELECT DISTINCT e, v FROM facts WHERE a = ")
        || sql.starts_with("SELECT DISTINCT e FROM json_each(")
    {
        TYPE_SCANS.set(TYPE_SCANS.get() + 1);
    }
    if sql.starts_with("SELECT DISTINCT e FROM facts WHERE a = ") {
        HIERARCHY_READS.set(HIERARCHY_READS.get() + 1);
    }
}

/// `typed` notes, every second one through a subclass. The first `tracked` of
/// them have an item, and so has one node that is not a note.
fn notes(typed: usize, tracked: usize) -> Store {
    let mut ttl = String::from(
        "@prefix ex: <http://example.org/> .
         @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
         ex:Memo rdfs:subClassOf ex:Note .\n",
    );
    for i in 0..typed {
        let class = ["Note", "Memo"][i % 2];
        writeln!(ttl, "ex:d{i} a ex:{class} .").unwrap();
        if i < tracked {
            writeln!(ttl, "ex:d{i} ex:trackedBy ex:item{i} .").unwrap();
        }
    }
    ttl.push_str("ex:other ex:trackedBy ex:item0 .\n");
    let mut store = Store::open_in_memory().unwrap();
    ingest_rdf(
        &mut store,
        ttl.as_bytes(),
        RdfFormat::Turtle,
        None,
        "2026-01-01T00:00:00Z",
        None,
        None,
    )
    .unwrap();
    store
}

/// Rows, type evaluations and hierarchy reads of one query.
fn measure(store: &Store, body: &str) -> (usize, usize, usize) {
    TYPE_SCANS.set(0);
    HIERARCHY_READS.set(0);
    store
        .conn
        .trace_v2(TraceEventCodes::SQLITE_TRACE_STMT, Some(count_statements));
    let text = format!("PREFIX ex: <http://example.org/> SELECT ?d ?t WHERE {{ {body} }}");
    let result = query(store, &text).unwrap();
    store.conn.trace_v2(TraceEventCodes::empty(), None);
    (result.rows().len(), TYPE_SCANS.get(), HIERARCHY_READS.get())
}

#[test]
fn a_type_test_does_not_run_once_per_row() {
    const TYPED: usize = 1_200;
    // Tracked notes in percent, and the type evaluations they may cost.
    // At 100% the type runs first: one statement for each of its two classes.
    let cases = [(1, 1), (50, (TYPED / 2 + 1).div_ceil(BATCH)), (100, 2)];
    for (percent, expected) in cases {
        let tracked = TYPED * percent / 100;
        let store = notes(TYPED, tracked);
        for body in [
            "?d a ex:Note . ?d ex:trackedBy ?t",
            "?d ex:trackedBy ?t . ?d a ex:Note",
        ] {
            let (rows, scans, hierarchy) = measure(&store, body);
            assert_eq!(rows, tracked, "{percent}%: {body}");
            assert_eq!(scans, expected, "type evaluations at {percent}%: {body}");
            // Two classes, read by the plan (at most twice) and by the step.
            assert!(
                (1..=6).contains(&hierarchy),
                "{hierarchy} hierarchy reads at {percent}%: {body}"
            );
        }
    }
}
