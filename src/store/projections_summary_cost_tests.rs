//! The measured read-cost envelope of a project summary.
//!
//! Cost is counted in SQLite VM instructions through the progress handler,
//! which is deterministic for a given store and query, so these bounds are
//! falsifiable rather than timing-dependent. The envelope they pin:
//!
//! - a summary's cost depends only on the projection rows of the graph it
//!   reads (and, with a certificate, that graph's class members), never on
//!   other graphs or on facts the projection does not carry;
//! - within that graph it grows linearly with the rows, not faster.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value as JsonValue, json};

use super::{ProjectionCertificate, ProjectionSummary};
use crate::Store;
use crate::config::{ProjectionColumnConfig, ProjectionConfig};

const EX: &str = "http://ex.test/";
const BOARD: &str = "urn:test:board";
const OTHER: &str = "urn:test:other";
/// VM instructions per progress callback.
const STEP: i32 = 100;

fn def() -> ProjectionConfig {
    let col = |name: &str| ProjectionColumnConfig {
        name: name.into(),
        predicate: format!("{EX}{name}"),
        time: false,
        equals: None,
    };
    ProjectionConfig {
        validity: false,
        name: "items".into(),
        key: format!("{EX}status"),
        columns: ["identifier", "kind", "priority", "assignee", "blocked_by"]
            .into_iter()
            .map(col)
            .collect(),
    }
}

/// `n` items in `graph`, identifiers starting at `from`, spread over a few
/// statuses, kinds, priorities and assignees.
fn items(store: &mut Store, graph: &str, from: usize, n: usize) {
    let mut ttl = format!("@prefix ex: <{EX}> . ");
    for i in from..from + n {
        let status = ["open", "closed", "in_progress"][i % 3];
        let kind = ["task", "bug"][i % 2];
        ttl.push_str(&format!(
            "ex:i{i} a ex:Item ; ex:status \"{status}\" ; ex:identifier \"s-{i}\" ; \
             ex:kind \"{kind}\" ; ex:priority \"{}\" ; ex:assignee \"a{}\" .\n",
            i % 4,
            i % 5
        ));
    }
    crate::tool_knot(
        store,
        &json!({"graph": graph, "turtle": ttl, "timestamp": "2026-12-11T00:00:00Z"}),
    )
    .unwrap();
}

/// Facts on board items that no projection column carries.
fn unprojected(store: &mut Store, graph: &str, n: usize) {
    let mut ttl = format!("@prefix ex: <{EX}> . ");
    for i in 0..n {
        ttl.push_str(&format!("ex:i{} ex:note \"note {i}\" .\n", i % 40));
    }
    crate::tool_knot(
        store,
        &json!({"graph": graph, "turtle": ttl, "timestamp": "2026-12-11T00:00:00Z"}),
    )
    .unwrap();
}

fn store_with(board_rows: usize) -> Store {
    let mut store = Store::open_in_memory().unwrap();
    store.install_projections(&[def()]).unwrap();
    store.graph_create(BOARD).unwrap();
    store.graph_create(OTHER).unwrap();
    items(&mut store, BOARD, 0, board_rows);
    store
}

/// One full board summary over `BOARD`, and its cost in progress callbacks.
fn measured(store: &Store, certified: bool) -> (JsonValue, usize) {
    let open = [json!("open")];
    let none = [JsonValue::Null];
    let counts = [("ready", vec![("key", &open[..]), ("blocked_by", &none[..])])];
    let class = format!("{EX}Item");
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = calls.clone();
    store
        .conn
        .progress_handler(
            STEP,
            Some(move || {
                counter.fetch_add(1, Ordering::Relaxed);
                false
            }),
        )
        .unwrap();
    let out = store.summarize_projection(
        &def(),
        &ProjectionSummary {
            graph: BOARD,
            dimensions: &["key", "kind", "priority", "assignee"],
            counts: &counts,
            certificate: certified.then(|| ProjectionCertificate {
                class: &class,
                unique: &["identifier"],
            }),
            ..Default::default()
        },
    );
    store
        .conn
        .progress_handler(0, None::<fn() -> bool>)
        .unwrap();
    (out.unwrap(), calls.load(Ordering::Relaxed))
}

#[test]
fn summary_cost_ignores_other_graphs_and_unprojected_facts() {
    for certified in [false, true] {
        let mut store = store_with(40);
        let (before, cost) = measured(&store, certified);
        assert_eq!(before["total"], 40);
        assert!(cost > 0, "the handler observed the summary");
        // 50x the board's rows in another graph, and 20 unprojected facts per
        // board item in the board graph itself.
        items(&mut store, OTHER, 1000, 2000);
        unprojected(&mut store, BOARD, 800);
        let (after, grown) = measured(&store, certified);
        assert_eq!(after["total"], 40);
        assert_eq!(after["dimensions"], before["dimensions"]);
        // Allow a few callbacks for B-tree depth; a scan of the new rows
        // would cost hundreds.
        assert!(
            grown <= cost + cost / 10 + 2,
            "certified={certified}: {cost} -> {grown} callbacks after unrelated growth"
        );
    }
}

#[test]
fn summary_cost_grows_linearly_with_the_graphs_rows() {
    for certified in [false, true] {
        let (_, small) = measured(&store_with(250), certified);
        let (out, large) = measured(&store_with(1000), certified);
        assert_eq!(out["total"], 1000);
        if certified {
            assert_eq!(out["certificate"]["members_without_key"], 0);
        }
        // 4x the rows: at least 2x the work (it is a real per-row read, not a
        // stored counter) and at most 6x (linear, not quadratic).
        assert!(
            large >= small * 2 && large <= small * 6,
            "certified={certified}: 250 rows cost {small}, 1000 rows cost {large}"
        );
    }
}
