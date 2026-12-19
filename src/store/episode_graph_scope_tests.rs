//! Graph scope of `retract_episode` when one episode source wrote facts into
//! ROOT and into registered named graphs.
//!
//! Each fact must be retracted in the graph that owns it: the reported count
//! has to match what disappears from current reads, other producers' facts and
//! unrelated graphs stay untouched, history still shows the closed facts, and a
//! refusal in any graph writes nothing anywhere.
use crate::store::ops::{OrphanPolicy, RetractEpisodeOutcome};
use crate::store::*;
use crate::types::{Op, Value};

const TS: &str = "2026-01-01T00:00:00Z";
const LATER: &str = "2026-02-01T00:00:00Z";

fn assert_in(store: &mut Store, graph: i64, source: &str, e: i64, a: i64, v: &str) {
    store
        .transact_to_graph(
            &[Datum {
                entity: e,
                attribute: a,
                value: Value::Str(v.into()),
                valid_from: "2026-01-01".into(),
                valid_to: None,
                op: Op::Assert,
            }],
            TS,
            None,
            Some(source),
            graph,
        )
        .unwrap();
}

fn triples(store: &Store, graph: i64) -> Vec<(i64, i64, Value)> {
    let mut rows: Vec<_> = store
        .current_facts_in_graph(graph)
        .unwrap()
        .into_iter()
        .map(|f| (f.entity, f.attribute, f.value))
        .collect();
    rows.sort_by(|x, y| format!("{x:?}").cmp(&format!("{y:?}")));
    rows.dedup();
    rows
}

fn as_of(store: &Store, tx: i64, graph: i64) -> Vec<(i64, i64, Value)> {
    let at = AsOf {
        tx: Some(tx),
        valid_at: None,
    };
    let mut rows: Vec<_> = store
        .facts_as_of_in_graph(&at, graph)
        .unwrap()
        .into_iter()
        .map(|f| (f.entity, f.attribute, f.value))
        .collect();
    rows.sort_by(|x, y| format!("{x:?}").cmp(&format!("{y:?}")));
    rows.dedup();
    rows
}

fn written(outcome: &RetractEpisodeOutcome) -> Vec<(i64, usize)> {
    outcome
        .graphs
        .iter()
        .map(|g| (g.graph, g.retracted))
        .collect()
}

struct Fixture {
    store: Store,
    named: i64,
    other: i64,
    alice: i64,
    bob: i64,
    carol: i64,
    name: i64,
}

/// `episode:ep` writes bob into ROOT and alice into `named`. A different source
/// writes the identical alice triple into ROOT, and carol into an unrelated
/// named graph.
fn fixture() -> Fixture {
    let mut store = Store::open_in_memory().unwrap();
    let named = store.graph_create("https://example.org/g/named").unwrap();
    let other = store.graph_create("https://example.org/g/other").unwrap();
    let alice = store.intern("http://example.org/alice").unwrap();
    let bob = store.intern("http://example.org/bob").unwrap();
    let carol = store.intern("http://example.org/carol").unwrap();
    let name = store.intern("http://example.org/name").unwrap();
    assert_in(&mut store, 0, "episode:ep", bob, name, "Bob");
    assert_in(&mut store, named, "episode:ep", alice, name, "Alice");
    assert_in(&mut store, 0, "other-producer", alice, name, "Alice");
    assert_in(&mut store, other, "other-producer", carol, name, "Carol");
    Fixture {
        store,
        named,
        other,
        alice,
        bob,
        carol,
        name,
    }
}

#[test]
fn same_source_root_and_named_episode_retracts_in_each_owning_graph() {
    let mut f = fixture();
    let before_tx = f.store.latest_tx_id().unwrap();
    let other_before = triples(&f.store, f.other);
    let named_before = triples(&f.store, f.named);
    let root_before = triples(&f.store, 0);
    let alice = (f.alice, f.name, Value::Str("Alice".into()));
    assert_eq!(named_before, vec![alice.clone()]);

    let outcome = f
        .store
        .retract_episode_with_policy("ep", LATER, None, OrphanPolicy::Allow)
        .unwrap();
    let mut selected: Vec<_> = outcome.retracted.iter().map(|x| x.entity).collect();
    selected.sort_unstable();
    let mut expected = vec![f.alice, f.bob];
    expected.sort_unstable();
    assert_eq!(selected, expected);
    assert_eq!(written(&outcome), vec![(0, 1), (f.named, 1)]);
    assert_eq!(outcome.tx_id, outcome.graphs[1].tx_id);

    // Every reported retraction left current reads: ROOT lost bob, the named
    // graph lost alice, and nothing else changed.
    let root_after = triples(&f.store, 0);
    let named_after = triples(&f.store, f.named);
    assert_eq!(
        root_after,
        vec![alice.clone()],
        "other producer's ROOT copy"
    );
    assert!(
        named_after.is_empty(),
        "named-graph fact is no longer current"
    );
    let gone = (root_before.len() - root_after.len()) + (named_before.len() - named_after.len());
    assert_eq!(gone, outcome.retracted.len());
    assert_eq!(triples(&f.store, f.other), other_before);
    assert_eq!(
        triples(&f.store, f.other),
        vec![(f.carol, f.name, Value::Str("Carol".into()))]
    );

    // History is preserved: as of the last pre-retraction transaction both
    // graphs still read as they did.
    assert_eq!(as_of(&f.store, before_tx, f.named), named_before);
    assert_eq!(as_of(&f.store, before_tx, 0), root_before);

    // Idempotent: a second retraction finds nothing current.
    let again = f
        .store
        .retract_episode_with_policy("ep", LATER, None, OrphanPolicy::Allow)
        .unwrap();
    assert_eq!(again.tx_id, crate::episode::NOOP_TX);
    assert!(again.retracted.is_empty() && again.graphs.is_empty());
}

#[test]
fn named_only_episode_retracts_in_the_named_graph() {
    let mut store = Store::open_in_memory().unwrap();
    let named = store.graph_create("https://example.org/g/named").unwrap();
    let alice = store.intern("http://example.org/alice").unwrap();
    let name = store.intern("http://example.org/name").unwrap();
    assert_in(&mut store, named, "episode:solo", alice, name, "Alice");
    let root_before = triples(&store, 0);

    let outcome = store
        .retract_episode_with_policy("solo", LATER, None, OrphanPolicy::Allow)
        .unwrap();
    assert_eq!(outcome.retracted.len(), 1);
    assert_eq!(written(&outcome), vec![(named, 1)]);
    assert!(triples(&store, named).is_empty());
    assert_eq!(triples(&store, 0), root_before, "ROOT gained nothing");
}

#[test]
fn episode_spanning_two_named_graphs_retracts_both_and_spares_a_third() {
    let mut f = fixture();
    let third = f.store.graph_create("https://example.org/g/third").unwrap();
    assert_in(&mut f.store, f.other, "episode:ep", f.bob, f.name, "Robert");
    assert_in(
        &mut f.store,
        third,
        "other-producer",
        f.bob,
        f.name,
        "Robert",
    );
    let third_before = triples(&f.store, third);

    let outcome = f
        .store
        .retract_episode_with_policy("ep", LATER, None, OrphanPolicy::Allow)
        .unwrap();
    assert_eq!(written(&outcome), vec![(0, 1), (f.named, 1), (f.other, 1)]);
    assert!(triples(&f.store, f.named).is_empty());
    assert_eq!(
        triples(&f.store, f.other),
        vec![(f.carol, f.name, Value::Str("Carol".into()))],
        "only the episode's fact left the second graph"
    );
    assert_eq!(triples(&f.store, third), third_before);
}

#[test]
fn root_only_episode_keeps_its_single_root_transaction() {
    let mut store = Store::open_in_memory().unwrap();
    let named = store.graph_create("https://example.org/g/named").unwrap();
    let bob = store.intern("http://example.org/bob").unwrap();
    let name = store.intern("http://example.org/name").unwrap();
    assert_in(&mut store, 0, "episode:root", bob, name, "Bob");
    assert_in(&mut store, named, "other-producer", bob, name, "Bob");

    let (tx, retracted) = store.retract_episode("root", LATER, None).unwrap();
    assert_eq!(retracted.len(), 1);
    assert_eq!(tx, store.latest_tx_id().unwrap());
    assert!(triples(&store, 0).is_empty());
    assert_eq!(
        triples(&store, named),
        vec![(bob, name, Value::Str("Bob".into()))]
    );
}

/// An episode that re-asserts a value another source already holds becomes a
/// co-owner; retracting it releases only its claim, in ROOT and in a named
/// graph alike, and the value stays current for its remaining owner.
#[test]
fn co_owned_named_and_root_facts_release_only_the_episode_claim() {
    let mut store = Store::open_in_memory().unwrap();
    let named = store.graph_create("https://example.org/g/named").unwrap();
    let alice = store.intern("http://example.org/alice").unwrap();
    let name = store.intern("http://example.org/name").unwrap();
    for g in [0, named] {
        assert_in(&mut store, g, "episode:first", alice, name, "Alice");
        assert_in(&mut store, g, "episode:co", alice, name, "Alice");
    }
    let held = vec![(alice, name, Value::Str("Alice".into()))];

    let co = store
        .retract_episode_with_policy("co", LATER, None, OrphanPolicy::Allow)
        .unwrap();
    assert_eq!(written(&co), vec![(0, 1), (named, 1)]);
    assert_eq!(triples(&store, 0), held);
    assert_eq!(triples(&store, named), held);

    // The remaining owner's retraction now removes the value in both graphs.
    let first = store
        .retract_episode_with_policy("first", LATER, None, OrphanPolicy::Allow)
        .unwrap();
    assert_eq!(written(&first), vec![(0, 1), (named, 1)]);
    assert!(triples(&store, 0).is_empty());
    assert!(triples(&store, named).is_empty());
}

/// The row owner leaves first: the co-owner is promoted in its own graph and
/// the value stays current there.
#[test]
fn named_graph_row_owner_retraction_promotes_the_co_owner() {
    let mut store = Store::open_in_memory().unwrap();
    let named = store.graph_create("https://example.org/g/named").unwrap();
    let alice = store.intern("http://example.org/alice").unwrap();
    let name = store.intern("http://example.org/name").unwrap();
    assert_in(&mut store, named, "episode:first", alice, name, "Alice");
    assert_in(&mut store, named, "episode:co", alice, name, "Alice");

    let first = store
        .retract_episode_with_policy("first", LATER, None, OrphanPolicy::Allow)
        .unwrap();
    assert_eq!(written(&first), vec![(named, 1)]);
    assert_eq!(
        triples(&store, named),
        vec![(alice, name, Value::Str("Alice".into()))]
    );
    let co = store
        .retract_episode_with_policy("co", LATER, None, OrphanPolicy::Allow)
        .unwrap();
    assert_eq!(written(&co), vec![(named, 1)]);
    assert!(triples(&store, named).is_empty());
}

/// Identity orphans are judged in the fact's own graph: a reference in the
/// named graph keeps the named-graph label alive under `preserve`, and
/// `refuse` names the graph.
#[test]
fn named_graph_identity_is_judged_in_that_graph() {
    let mut store = Store::open_in_memory().unwrap();
    let named = store.graph_create("https://example.org/g/named").unwrap();
    let alice = store.intern("http://example.org/alice").unwrap();
    let bob = store.intern("http://example.org/bob").unwrap();
    let knows = store.intern("http://example.org/knows").unwrap();
    let label = store.intern(crate::namespace::RDFS_LABEL).unwrap();
    assert_in(&mut store, named, "episode:ep", alice, label, "Alice");
    store
        .transact_to_graph(
            &[Datum {
                entity: bob,
                attribute: knows,
                value: Value::Ref(alice),
                valid_from: "2026-01-01".into(),
                valid_to: None,
                op: Op::Assert,
            }],
            TS,
            None,
            Some("other-producer"),
            named,
        )
        .unwrap();
    let tx = store.latest_tx_id().unwrap();

    let err = store
        .retract_episode_with_policy("ep", LATER, None, OrphanPolicy::Refuse)
        .unwrap_err()
        .to_string();
    assert!(err.contains("https://example.org/g/named"), "{err}");
    assert_eq!(store.latest_tx_id().unwrap(), tx, "refusal wrote nothing");

    let kept = store
        .retract_episode_with_policy("ep", LATER, None, OrphanPolicy::Preserve)
        .unwrap();
    assert_eq!(kept.orphans.len(), 1);
    assert_eq!(kept.orphans[0].graph, named);
    assert_eq!(kept.preserved_identity.len(), 1);
    assert!(kept.retracted.is_empty());
    assert!(
        triples(&store, named).contains(&(alice, label, Value::Str("Alice".into()))),
        "the named-graph label survives"
    );
}

/// A graph-write refusal in a later graph discards the earlier graphs'
/// retractions too: the store reads exactly as before.
#[test]
fn refusal_in_one_graph_leaves_every_graph_unchanged() {
    let mut f = fixture();
    // Mark the named graph frozen without relocating its rows, so selection
    // still finds the episode's fact and the write path must refuse it.
    f.store
        .conn
        .execute(
            "UPDATE graphs SET lifecycle = 'frozen' WHERE g = ?1",
            [f.named],
        )
        .unwrap();
    let tx = f.store.latest_tx_id().unwrap();
    let before: Vec<_> = [0, f.named, f.other]
        .iter()
        .map(|g| triples(&f.store, *g))
        .collect();

    let err = f
        .store
        .retract_episode_with_policy("ep", LATER, None, OrphanPolicy::Allow)
        .unwrap_err();
    assert!(err.to_string().contains("FROZEN"), "{err}");
    assert_eq!(f.store.latest_tx_id().unwrap(), tx, "nothing committed");
    let after: Vec<_> = [0, f.named, f.other]
        .iter()
        .map(|g| triples(&f.store, *g))
        .collect();
    assert_eq!(after, before);
    assert!(after[0].contains(&(f.bob, f.name, Value::Str("Bob".into()))));
}

#[cfg(feature = "shacl")]
#[test]
fn named_graph_shape_refusal_leaves_every_graph_unchanged() {
    const REJECT: &str = r#"
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix ex: <urn:t:> .
ex:PersonShape a sh:NodeShape ;
    sh:targetClass ex:Person ;
    sh:property [ sh:path ex:name ; sh:minCount 1 ; sh:message "a Person has a name" ] .
"#;
    let mut store = Store::open_in_memory_test_ns().unwrap();
    let named = store.graph_create("https://example.org/g/named").unwrap();
    let carol = store.intern("urn:t:carol").unwrap();
    let bob = store.intern("urn:t:bob").unwrap();
    let name = store.intern("urn:t:name").unwrap();
    let rdf_type = store.intern(crate::namespace::RDF_TYPE).unwrap();
    let person = store.intern("urn:t:Person").unwrap();
    store
        .transact_to_graph(
            &[Datum {
                entity: carol,
                attribute: rdf_type,
                value: Value::Ref(person),
                valid_from: "2026-01-01".into(),
                valid_to: None,
                op: Op::Assert,
            }],
            TS,
            None,
            Some("other-producer"),
            named,
        )
        .unwrap();
    assert_in(&mut store, named, "episode:ep", carol, name, "Carol");
    assert_in(&mut store, 0, "episode:ep", bob, name, "Bob");
    store.load_shapes("people", REJECT, TS).unwrap();
    store.shacl_config_mut().validate_on_write = true;
    let tx = store.latest_tx_id().unwrap();
    let before = (triples(&store, 0), triples(&store, named));

    let err = store
        .retract_episode_with_policy("ep", LATER, None, OrphanPolicy::Allow)
        .unwrap_err()
        .to_string();
    assert!(err.contains("a Person has a name"), "{err}");
    assert_eq!(store.latest_tx_id().unwrap(), tx, "nothing written");
    assert_eq!((triples(&store, 0), triples(&store, named)), before);
}

#[test]
fn tool_response_names_each_owning_graph() {
    let mut f = fixture();
    let out = crate::tool_retract_episode(
        &mut f.store,
        &serde_json::json!({"episode": "ep", "on_orphan": "allow", "timestamp": LATER}),
    )
    .unwrap();
    assert_eq!(out["retracted"], 2);
    assert_eq!(
        out["graphs"],
        serde_json::json!([
            {"graph": crate::schema::ROOT_GRAPH_IRI, "tx_id": out["graphs"][0]["tx_id"], "retracted": 1},
            {"graph": "https://example.org/g/named", "tx_id": out["tx_id"], "retracted": 1},
        ])
    );
}
