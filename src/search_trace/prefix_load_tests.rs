//! Prefix loading in the final graph merge, and the call that owns a record.
use super::*;
use crate::Store;
use crate::search_outcome::Operation;
use crate::search_outcome::observation::{Call, Surface};

const AT: &str = "2026-12-23T00:00:00Z";

/// Two graphs, so a default search merges shards, and a shape large enough
/// that its first parse takes measurable time.
fn fixture() -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.db").to_str().unwrap().to_owned();
    let mut store = Store::open(&path).unwrap();
    store.initialize_lexical_index().unwrap();
    for (graph, entity) in [(None, "urn:ex:root"), (Some("urn:graph:b"), "urn:ex:named")] {
        let id = graph.map_or(0, |g| store.graph_create(g).unwrap());
        let data = format!("<{entity}> <http://www.w3.org/2000/01/rdf-schema#label> \"needle\" .");
        crate::rdf::ingest_rdf_to_graph(
            &mut store,
            data.as_bytes(),
            oxrdfio::RdfFormat::Turtle,
            None,
            AT,
            None,
            None,
            id,
        )
        .unwrap();
    }
    while !store.backfill_lexical_batch(100).unwrap().complete {}
    let mut shape = String::from("@prefix ex: <urn:ex:> .\n");
    for n in 0..40_000 {
        shape.push_str(&format!("ex:s{n} ex:p ex:o{n} .\n"));
    }
    store
        .conn
        .execute(
            "INSERT INTO shapes(name,turtle,loaded_at,valid_from) VALUES('fixture',?1,?2,?2)",
            [shape.as_str(), AT],
        )
        .unwrap();
    (dir, path)
}

fn request(verbose: bool) -> Value {
    json!({"mode":"keyword","query":"needle","all_graphs":true,"verbose":verbose})
}

/// Search as the HTTP handler does, recording even a fast request.
fn traced(store: &Store, input: &Value) -> (Value, Value) {
    let (result, slow) = observe(Endpoint::Search, Stopwatch::start(), 0, || {
        std::thread::sleep(std::time::Duration::from_millis(2));
        crate::tool_search(store, input)
    });
    (result.unwrap(), slow.expect("record above the threshold"))
}

#[test]
fn a_merge_that_compacts_measures_its_prefix_load() {
    let (_dir, path) = fixture();
    let store = Store::open(&path).unwrap();
    let (cold_out, cold) = traced(&store, &request(false));
    assert_eq!(cold_out["search_scope"]["searched"], 2, "{cold_out}");
    let load = cold["phase_ms"]["prefix_load"].as_u64().unwrap();
    assert!(load > 0, "first load parses the shape: {cold}");
    assert!(load <= cold["pipeline_ms"].as_u64().unwrap(), "{cold}");
    // A memoized load still ran, so it is a measured duration, not null.
    let (warm_out, warm) = traced(&store, &request(false));
    assert!(warm["phase_ms"]["prefix_load"].is_u64(), "{warm}");
    assert_eq!(warm_out["results"], cold_out["results"]);
}

#[test]
fn a_merge_that_keeps_full_iris_leaves_prefix_load_null() {
    let (_dir, path) = fixture();
    let store = Store::open(&path).unwrap();
    let (out, slow) = traced(&store, &request(true));
    assert_eq!(out["search_scope"]["searched"], 2, "{out}");
    assert_eq!(out["count"], 2, "{out}");
    let phases = slow["phase_ms"].as_object().unwrap();
    assert!(phases.contains_key("prefix_load"));
    assert!(phases["prefix_load"].is_null(), "{slow}");
}

#[test]
fn tracing_does_not_change_search_results() {
    let (_dir, path) = fixture();
    let store = Store::open(&path).unwrap();
    for (verbose, entity) in [(false, "ex:root"), (true, "urn:ex:root")] {
        let plain = crate::tool_search(&store, &request(verbose)).unwrap();
        let (out, _) = traced(&store, &request(verbose));
        assert_eq!(out, plain);
        let rows = out["results"].as_array().unwrap();
        assert!(rows.iter().any(|row| row["entity"] == entity), "{out}");
    }
    // Explained shard coverage keeps its published phase vocabulary.
    let mut explained = request(false);
    explained["explain"] = json!(true);
    let out = crate::tool_search(&store, &explained).unwrap();
    for shard in out["search_scope"]["shards"].as_array().unwrap() {
        let phases = shard["phase_ms"].as_object().unwrap();
        assert_eq!(phases.len(), 10);
        assert!(!phases.contains_key("prefix_load"));
    }
}

#[test]
fn overlapping_calls_keep_their_own_identity_and_prefix_load() {
    let (_dir, path) = fixture();
    let barrier = std::sync::Barrier::new(4);
    let seen: Vec<_> = std::thread::scope(|threads| {
        let workers: Vec<_> = (0..4)
            .map(|n| {
                let (path, barrier) = (&path, &barrier);
                threads.spawn(move || {
                    let store = Store::open_read_only(path).unwrap();
                    let verbose = n % 2 == 0;
                    let call = Call::new(Surface::Http, Operation::Search);
                    let (result, slow) = call.scope(|| {
                        observe(Endpoint::Search, Stopwatch::start(), 0, || {
                            // Every pipeline is open before any search starts,
                            // and stays open until every search has finished.
                            barrier.wait();
                            let out = crate::tool_search(&store, &request(verbose));
                            std::thread::sleep(std::time::Duration::from_millis(2));
                            barrier.wait();
                            out
                        })
                    });
                    result.unwrap();
                    let slow = slow.unwrap();
                    let load = &slow["phase_ms"]["prefix_load"];
                    assert_eq!(load.is_null(), verbose, "{slow}");
                    let id = call.finish(Some(200), None).unwrap().logical_call_id;
                    assert!(id.is_some());
                    assert_eq!(slow["logical_call_id"], json!(id));
                    id
                })
            })
            .collect();
        workers.into_iter().map(|w| w.join().unwrap()).collect()
    });
    let distinct: std::collections::BTreeSet<_> = seen.iter().collect();
    assert_eq!(distinct.len(), 4);
    // The thread's call is restored, so later work cannot inherit it.
    assert!(crate::search_outcome::observation::active_call_id().is_none());
}
