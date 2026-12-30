//! Readers share one scan per committed state. Only a commit inside a
//! worker's version check forces that worker to scan independently.
use super::*;
use crate::lexical::shared::gate::Point::{self, BeforePin, Between};
use crate::lexical::shared::{counts, gate};
use crate::metrics::search_shards::fanout;
use std::sync::atomic::{AtomicUsize, Ordering};

const GRAPHS: usize = 20;

fn many_graphs() -> (tempfile::TempDir, Store, Vec<String>) {
    let (dir, mut store) = fixture();
    let mut graphs = vec![ROOT.to_owned(), "urn:memory:directives".to_owned()];
    for i in graphs.len()..GRAPHS {
        let graph = format!("urn:graph:{i}");
        // Leave some graphs without a match: they still need a scan.
        let text = if i % 3 == 0 {
            "unrelated"
        } else {
            "dinosaur names"
        };
        add(&mut store, Some(&graph), &format!("urn:entity:{i}"), text);
        graphs.push(graph);
    }
    while !store.backfill_lexical_batch(100).unwrap().complete {}
    (dir, store, graphs)
}

struct Exposure {
    response: Value,
    eligible: usize,
    attached: usize,
    independent: usize,
    shared: usize,
    commits: usize,
}

/// Search with `slots` readers, committing once at each listed boundary.
fn expose(store: &Store, graphs: &[String], slots: usize, at: &[Point]) -> Exposure {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let path = store.conn.path().unwrap().to_owned();
    let mut reader = Store::open_read_only(&path).unwrap();
    reader.search_config_mut().max_search_shards = slots;
    reader.search_config_mut().shard_timeout_ms = 30_000;
    // The writer is its own connection, as a concurrent client would be.
    let writer = Store::open(&path).unwrap();
    let (tx, committed) = mpsc::channel();
    let at = at.to_vec();
    let gate = gate::install(&path, move |decided| {
        if at.contains(&decided) {
            let iri = format!("urn:commit:{}", NEXT.fetch_add(1, Ordering::Relaxed));
            // Changes the database version without changing any result or
            // recording a transaction.
            writer.intern(&iri).unwrap();
            tx.send(iri).unwrap();
        }
    });
    counts::reset(&path);
    fanout::observed::start(&path);
    let input = json!({"graphs":graphs,"mode":"keyword","query":"dinosaur names","limit":10,"verbose":true});
    let response = crate::tool_search(&reader, &input).unwrap();
    let [independent, shared] = counts::finish(&path);
    let recorded = fanout::observed::finish(&path);
    let [eligible, attached] = gate.counts();
    assert_eq!(
        recorded,
        [[independent, shared], [eligible - attached, attached]]
    );
    drop(gate);
    let iris: Vec<String> = committed.try_iter().collect();
    for iri in &iris {
        assert!(store.lookup(iri).unwrap().is_some(), "{iri} not committed");
    }
    Exposure {
        response,
        eligible,
        attached,
        independent,
        shared,
        commits: iris.len(),
    }
}

/// Every graph answered, and identically to the control.
fn assert_parity(run: &Exposure, control: &Exposure) {
    let scope = &run.response["search_scope"];
    assert_eq!(scope["partial"], false, "{scope}");
    assert_eq!(scope["searched"], GRAPHS);
    assert_eq!(run.eligible, GRAPHS);
    assert_eq!(run.response["results"], control.response["results"]);
    let coverage = |run: &Exposure| {
        run.response["search_scope"]["shards"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| {
                (
                    s["graph"].clone(),
                    s["status"].clone(),
                    s["as_of_tx"].clone(),
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(coverage(run), coverage(control));
}

/// The comparison means nothing unless the undisturbed search shares one scan.
fn control(store: &Store, graphs: &[String], slots: usize) -> Exposure {
    let run = expose(store, graphs, slots, &[]);
    assert_eq!(run.commits, 0);
    assert_eq!([run.eligible, run.attached], [GRAPHS, GRAPHS]);
    assert_eq!([run.independent, run.shared], [0, 1]);
    assert!(!run.response["results"].as_array().unwrap().is_empty());
    run
}

#[test]
fn one_commit_between_workers_splits_shared_scans() {
    let (_dir, store, graphs) = many_graphs();
    for slots in [1, 4, 16] {
        let control = control(&store, &graphs, slots);
        for n in [0, 1, 10, 19, 20] {
            let at = &[Between(n)];
            let run = expose(&store, &graphs, slots, at);
            assert_parity(&run, &control);
            assert_eq!(run.commits, 1, "slots={slots} at={at:?}");
            assert_eq!(run.attached, GRAPHS, "slots={slots} at={at:?}");
            assert_eq!(
                [run.independent, run.shared],
                [0, 1 + usize::from(n > 0 && n < GRAPHS)],
                "slots={slots} at={at:?}"
            );
        }
    }
}

#[test]
fn repeated_commits_share_one_scan_per_state() {
    let (_dir, store, graphs) = many_graphs();
    let control = control(&store, &graphs, 4);
    for (first, scans) in [(0, 3), (5, 4)] {
        let at = &[Between(first), Between(6), Between(15)];
        let run = expose(&store, &graphs, 4, at);
        assert_parity(&run, &control);
        assert_eq!(run.commits, 3);
        assert_eq!(run.attached, GRAPHS);
        assert_eq!([run.independent, run.shared], [0, scans]);
    }
}

/// What the production counters record for one search of every graph.
fn counted(store: &Store, graphs: &[String], extra: &Value) -> [[usize; 2]; 2] {
    let path = store.conn.path().unwrap();
    let mut input = json!({"graphs":graphs,"mode":"keyword","query":"dinosaur names","limit":10});
    for (key, value) in extra.as_object().unwrap() {
        input[key] = value.clone();
    }
    let mut reader = Store::open_read_only(path).unwrap();
    reader.search_config_mut().shard_timeout_ms = 30_000;
    counts::reset(path);
    fanout::observed::start(path);
    let response = crate::tool_search(&reader, &input).unwrap();
    let recorded = fanout::observed::finish(path);
    let started: usize = counts::finish(path).iter().sum();
    assert_eq!(response["search_scope"]["searched"], GRAPHS, "{extra}");
    assert_eq!(response["search_scope"]["partial"], false, "{extra}");
    // Searches with their own scans must really have run them, uncounted.
    let expected = match extra["alpha"].as_f64() {
        Some(1.0) => 0,
        _ if recorded[0][1] == 1 => 1,
        _ => GRAPHS,
    };
    assert_eq!(started, expected, "scans started: {extra}");
    recorded
}

#[test]
fn searches_that_cannot_share_a_scan_are_not_counted() {
    let (_dir, store, graphs) = many_graphs();
    let shares = [[0, 1], [0, GRAPHS]];
    let hybrid = |alpha: f64| json!({"mode":"hybrid","alpha":alpha,"embedding":[1.0, 0.0]});
    for extra in [
        json!({}),
        json!({"group_ids":[]}),
        json!({"fields":["title"]}),
        hybrid(0.5),
    ] {
        assert_eq!(counted(&store, &graphs, &extra), shares, "{extra}");
    }
    for extra in [
        json!({"valid_at":AT}),
        json!({"entity_type":"urn:type"}),
        json!({"group_ids":["group"]}),
        json!({"fields":["title"],"valid_at":AT}),
        json!({"fields":["title"],"entity_type":"urn:type"}),
        hybrid(1.0),
    ] {
        assert_eq!(counted(&store, &graphs, &extra), [[0; 2]; 2], "{extra}");
    }
}

#[test]
fn production_counters_see_the_fallback() {
    let (_dir, store, graphs) = many_graphs();
    let control = control(&store, &graphs, 4);
    let interrupted = expose(&store, &graphs, 4, &[BeforePin(5)]);
    assert_parity(&interrupted, &control);
    assert_eq!(interrupted.commits, 1);
    assert_eq!(interrupted.attached, GRAPHS - 1);
    assert_eq!([interrupted.independent, interrupted.shared], [1, 2]);

    let before = fanout::totals();
    let at: Vec<_> = (5..GRAPHS).map(BeforePin).collect();
    let run = expose(&store, &graphs, 4, &at);
    assert_parity(&run, &control);
    assert_eq!(run.commits, 15);
    assert_eq!([run.attached, run.independent, run.shared], [5, 15, 1]);
    let after = fanout::totals();
    // Other tests may add to these process-wide counters, never subtract.
    assert!(after.0[0] - before.0[0] >= 20, "complete graphs");
    assert!(after.1[0] - before.1[0] >= 15, "independent scans");
    assert!(after.1[1] - before.1[1] >= 1, "shared scans");
    assert!(after.2[0] - before.2[0] >= 15, "refused");
    assert!(after.2[1] - before.2[1] >= 5, "attached");
}
