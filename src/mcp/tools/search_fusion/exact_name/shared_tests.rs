use serde_json::{Value as JsonValue, json};

use super::*;
use crate::mcp::tools::search_fusion::exact_name::lookup::counts;
use crate::mcp::tools::search_fusion::exact_name::tests::{AT, HOST, NODE, chunks, prepare, write};
use crate::time::{Deadline, set_request_deadline};

const ROOT: &str = crate::schema::ROOT_GRAPH_IRI;
const LATER: &str = "2026-12-03T00:00:00Z";
/// In two graphs, by label and by IRI, and in one group.
const TWIN: &str = "ex:twin a ex:Service ; rdfs:label \"Beta\"@en ; \
     <http://www.w3.org/ns/prov#wasGeneratedBy> ex:episode .\n\
     ex:episode <https://scbrown.github.io/quechua/ns#groupId> \"crew\" .";

/// ROOT and four named graphs. `g1` and `g2` hold one node, `g3` holds the host.
fn fixture() -> (tempfile::TempDir, Store, Vec<String>) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("names.db");
    let mut store = prepare(Store::open(path.to_str().unwrap()).unwrap());
    write(&mut store, 0, &chunks(0, 12));
    let mut graphs = vec![ROOT.to_owned()];
    for g in 1..5 {
        let iri = format!("urn:example:g{g}");
        let id = store.graph_create(&iri).unwrap();
        write(&mut store, id, &chunks(g * 100, g * 100 + 12));
        match g {
            1 | 2 => write(&mut store, id, TWIN),
            3 => write(&mut store, id, HOST),
            _ => {}
        }
        graphs.push(iri);
    }
    (dir, store, graphs)
}

fn shared_for(store: &Store) -> Arc<SharedNames> {
    let mut graphs = store.all_named_graph_ids().unwrap();
    graphs.push(0);
    let pin = SnapshotPin::start(store.conn.path().unwrap()).unwrap();
    SharedNames::new(pin, &graphs)
}

/// One graph's answer, on its own reader and snapshot, as a shard runs it.
fn shard(store: &Store, input: &JsonValue, share: Option<&Arc<SharedNames>>) -> String {
    let mut reader = Store::open_read_only(store.conn.path().unwrap()).unwrap();
    *reader.search_config_mut() = store.search_config().clone();
    reader.search_config_mut().parallel = false;
    reader.set_base_ns(store.base_ns());
    reader.set_embedding_provider(store.embedding_provider.clone().unwrap());
    let version = share.map(|s| s.version().unwrap());
    let _snapshot = reader.conn.unchecked_transaction().unwrap();
    reader.latest_tx_id().unwrap();
    let _attached = share.map(|s| s.attach(&reader, version.unwrap()).expect("same state"));
    crate::mcp::tools::search::single_search(&reader, input)
        .unwrap()
        .to_string()
}

#[test]
fn a_shared_lookup_gives_every_graph_its_own_unchanged_answer() {
    let (_dir, store, graphs) = fixture();
    let mut placed = 0;
    for query in [
        "alpha",
        "alpha host",
        "beta",
        "service twin",
        "alpha part",
        "\"alpha\"",
        "nothing here",
    ] {
        for filter in [
            json!({}),
            json!({"valid_at": LATER}),
            json!({"group_ids": ["crew"]}),
            json!({"entity_type": "https://example.org/Service"}),
        ] {
            for limit in [1, 50] {
                // One request can mix modes, so all of them share one lookup.
                let share = shared_for(&store);
                for mode in ["semantic", "hybrid", "keyword"] {
                    for graph in &graphs {
                        let mut input = json!({"query": query, "mode": mode, "limit": limit,
                            "graph": graph, "verbose": true});
                        for (key, value) in filter.as_object().unwrap() {
                            input[key] = value.clone();
                        }
                        let alone = shard(&store, &input, None);
                        assert_eq!(shard(&store, &input, Some(&share)), alone, "{input}");
                        placed += usize::from(alone.contains("exact_name"));
                    }
                }
            }
        }
    }
    assert!(placed > 50, "the fixture must exercise the rule: {placed}");
}

#[test]
fn a_node_in_two_graphs_is_first_in_both_and_an_excluded_graph_supplies_none() {
    let (_dir, mut store, _) = fixture();
    let first = |store: &Store| -> Vec<String> {
        let input = json!({"query": "beta", "mode": "keyword", "all_graphs": true, "limit": 50});
        let out = crate::tool_search(store, &input).unwrap();
        assert_eq!(out["search_scope"]["partial"], false, "{out}");
        let rows = out["results"].as_array().unwrap();
        let named = rows.iter().filter(|row| row["exact_name"].is_string());
        let mut named: Vec<String> = named
            .map(|row| row["graph"].as_str().unwrap().to_owned())
            .collect();
        named.sort();
        named
    };
    assert_eq!(first(&store), ["urn:example:g1", "urn:example:g2"]);
    store.search_config_mut().exclude_graphs = vec!["urn:example:g2".into()];
    assert_eq!(first(&store), ["urn:example:g1"]);
}

#[test]
fn index_reads_for_names_do_not_grow_with_the_number_of_graphs() {
    let (_dir, mut store, mut graphs) = fixture();
    let path = store.conn.path().unwrap().to_owned();
    for g in 5..40 {
        let iri = format!("urn:example:g{g}");
        let id = store.graph_create(&iri).unwrap();
        write(&mut store, id, &chunks(g * 100, g * 100 + 1));
        graphs.push(iri);
    }
    for mode in ["keyword", "hybrid", "semantic"] {
        for query in ["alpha", "alpha host", "nothing here"] {
            let reads = |count: usize| {
                let input = json!({"query": query, "mode": mode, "graphs": graphs[..count],
                    "limit": 5});
                counts::reset(&path);
                let out = crate::tool_search(&store, &input).unwrap();
                assert_eq!(out["search_scope"]["searched"], count, "{out}");
                counts::finish(&path)
            };
            let two = reads(2);
            assert!(two > 0);
            assert_eq!(reads(40), two, "{mode} {query}");
        }
    }
    for reader in store.search_readers.borrow().values() {
        let guard = reader.lock().unwrap();
        let reader = guard.as_ref().unwrap();
        assert!(reader.shared_names.borrow().is_none(), "still attached");
    }
}

#[test]
fn readers_that_start_after_a_commit_share_a_new_lookup() {
    let (_dir, mut store, _) = fixture();
    let path = store.conn.path().unwrap().to_owned();
    let share = shared_for(&store);
    let input = |graph: &str| json!({"query": "alpha", "mode": "keyword", "graph": graph, "limit": 5, "verbose": true});
    counts::reset(&path);
    assert!(shard(&store, &input("urn:example:g3"), Some(&share)).contains(NODE));
    assert!(!shard(&store, &input("urn:example:g4"), Some(&share)).contains(NODE));
    let before = counts::finish(&path);

    // A reader whose snapshot is older than its version shares nothing.
    let stale = Store::open_read_only(&path).unwrap();
    let version = share.version().unwrap();
    assert!(share.attach(&stale, version).is_none(), "no snapshot");
    let _snapshot = stale.conn.unchecked_transaction().unwrap();
    stale.latest_tx_id().unwrap();
    let id = store.lookup("urn:example:g4").unwrap().unwrap();
    write(&mut store, id, HOST);
    assert!(share.attach(&stale, version).is_none(), "a commit between");

    counts::reset(&path);
    assert!(shard(&store, &input("urn:example:g4"), Some(&share)).contains(NODE));
    let after = counts::finish(&path);
    assert!(after > 0 && before > 0);
    counts::reset(&path);
    assert!(shard(&store, &input("urn:example:g3"), Some(&share)).contains(NODE));
    assert_eq!(counts::finish(&path), 0, "the second lookup is shared too");
}

fn key() -> Key {
    Key {
        version: 1,
        query: "alpha".into(),
        valid_at: Some(AT.into()),
        keyword_index: true,
    }
}

#[test]
fn a_failed_lookup_is_kept_and_a_late_reader_stops_waiting() {
    let (_dir, store, _) = fixture();
    let share = shared_for(&store);
    let failed = share.get(key(), |_| Err(Error::Store("read failed".into())));
    assert!(failed.is_err());
    // The next graph reports the failure and does not read the indexes again.
    let next = share.get(key(), |_| unreachable!()).unwrap_err();
    assert!(next.to_string().contains("read failed"), "{next}");
    let other = Key {
        keyword_index: false,
        ..key()
    };
    let found: Found = Arc::default();
    assert!(share.get(other, |_| Ok(found.clone())).unwrap().is_some());

    let held = share.done.lock().unwrap();
    // No budget: never wait on another reader.
    assert!(share.get(key(), |_| unreachable!()).unwrap().is_none());
    let deadline = set_request_deadline(Some(Deadline::after_millis(5)));
    assert!(share.get(key(), |_| unreachable!()).is_err());
    drop(deadline);
    drop(held);

    let poisoned = shared_for(&store);
    std::thread::scope(|scope| {
        let poison = scope.spawn(|| poisoned.get(key(), |_| panic!("lookup")).is_ok());
        assert!(poison.join().is_err());
    });
    assert!(poisoned.get(key(), |_| unreachable!()).is_err());
}

#[test]
fn the_lookup_stops_between_index_reads_at_the_deadline() {
    let (_dir, store, _) = fixture();
    let _deadline = set_request_deadline(Some(Deadline::after_millis(0)));
    std::thread::sleep(std::time::Duration::from_millis(2));
    let lookup = Lookup {
        store: &store,
        graphs: &[0],
        at: None,
        keyword_index: true,
    };
    assert!(lookup.find("alpha").is_err());
}
