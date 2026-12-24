//! A type test next to a sparser pattern on the same subject is evaluated once
//! for the group, not once per row of the sparser pattern.

use std::cell::Cell;
use std::fmt::Write as _;

use oxrdfio::RdfFormat;
use rusqlite::trace::{TraceEvent, TraceEventCodes};

use crate::rdf::ingest_rdf;
use crate::sparql::query;
use crate::store::Store;

thread_local! {
    static TYPE_SCANS: Cell<usize> = const { Cell::new(0) };
}

#[allow(
    clippy::needless_pass_by_value,
    reason = "the rusqlite trace callback takes the event by value"
)]
fn count_type_scans(event: TraceEvent<'_>) {
    if let TraceEvent::Stmt(_, sql) = event
        && sql.starts_with("SELECT DISTINCT e, v FROM facts WHERE a = ")
    {
        TYPE_SCANS.set(TYPE_SCANS.get() + 1);
    }
}

#[test]
fn a_type_test_runs_once_for_the_group() {
    const TYPED: usize = 200;
    const TRACKED: usize = 40;
    let mut ttl = String::from("@prefix ex: <http://example.org/> .\n");
    for i in 0..TYPED {
        writeln!(ttl, "ex:d{i} a ex:Note .").unwrap();
        if i < TRACKED {
            writeln!(ttl, "ex:d{i} ex:trackedBy ex:item{i} .").unwrap();
        }
    }
    // Tracked, but not a note: the type test has to remove it.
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

    TYPE_SCANS.set(0);
    store
        .conn
        .trace_v2(TraceEventCodes::SQLITE_TRACE_STMT, Some(count_type_scans));
    let result = query(
        &store,
        "PREFIX ex: <http://example.org/> \
         SELECT ?d ?t WHERE { ?d a ex:Note ; ex:trackedBy ?t }",
    )
    .unwrap();
    store.conn.trace_v2(TraceEventCodes::empty(), None);

    assert_eq!(result.rows().len(), TRACKED);
    assert_eq!(TYPE_SCANS.get(), 1, "the type test ran once per row");
}
