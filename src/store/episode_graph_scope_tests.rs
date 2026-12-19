//! Graph scope of `retract_episode` when one episode source wrote facts into
//! ROOT and into a registered named graph.
//!
//! These tests pin what the cleanup does today. They do not promise rollback
//! of named-graph episode facts; they record the observed scope so a later
//! contract change has to update them deliberately.
use crate::store::ops::OrphanPolicy;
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
    rows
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
fn same_source_root_and_named_episode_cleanup_scope() {
    let mut f = fixture();
    let other_before = triples(&f.store, f.other);
    let named_before = triples(&f.store, f.named);
    assert_eq!(
        named_before,
        vec![(f.alice, f.name, Value::Str("Alice".into()))]
    );

    let outcome = f
        .store
        .retract_episode_with_policy("ep", LATER, None, OrphanPolicy::Allow)
        .unwrap();
    // Selection is by source across every graph: both of the episode's facts
    // are selected, including the one in the named graph.
    let mut selected: Vec<_> = outcome.retracted.iter().map(|x| x.entity).collect();
    selected.sort_unstable();
    let mut expected = vec![f.alice, f.bob];
    expected.sort_unstable();
    assert_eq!(selected, expected);

    // ROOT: the episode's own bob fact is gone. The other producer's identical
    // alice triple in ROOT survives, because the retraction is scoped to the
    // episode source.
    assert_eq!(
        triples(&f.store, 0),
        vec![(f.alice, f.name, Value::Str("Alice".into()))]
    );
    // The unrelated named graph is untouched.
    assert_eq!(triples(&f.store, f.other), other_before);
    assert_eq!(
        triples(&f.store, f.other),
        vec![(f.carol, f.name, Value::Str("Carol".into()))]
    );
    // CURRENT BEHAVIOUR: the retraction is written to ROOT (graph 0), so the
    // episode's named-graph fact is NOT retracted. Cleanup of an episode that
    // wrote into a named graph is not a rollback of that graph.
    assert_eq!(triples(&f.store, f.named), named_before);
}

#[test]
fn named_only_episode_cleanup_leaves_named_graph_unchanged() {
    let mut store = Store::open_in_memory().unwrap();
    let named = store.graph_create("https://example.org/g/named").unwrap();
    let alice = store.intern("http://example.org/alice").unwrap();
    let name = store.intern("http://example.org/name").unwrap();
    assert_in(&mut store, named, "episode:solo", alice, name, "Alice");
    let before = triples(&store, named);
    let root_before = triples(&store, 0);

    let outcome = store
        .retract_episode_with_policy("solo", LATER, None, OrphanPolicy::Allow)
        .unwrap();
    // The fact is selected and reported as retracted ...
    assert_eq!(outcome.retracted.len(), 1);
    // ... but the named graph still holds it, and ROOT gained nothing.
    assert_eq!(triples(&store, named), before);
    assert_eq!(triples(&store, 0), root_before);
}
