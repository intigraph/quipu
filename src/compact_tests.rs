use super::*;

const TS: &str = "2026-09-03T00:00:00Z";
const LATER: &str = "2026-09-03T00:00:01Z";

#[test]
fn shorter_alias_cannot_change_an_established_namespace() {
    let mut store = Store::open_in_memory().unwrap();
    store
        .load_shapes(
            "z-original",
            "@prefix established: <https://example.org/ns#> .",
            TS,
        )
        .unwrap();
    let before = PrefixMap::from_store(&store).unwrap();
    store
        .load_shapes("a-alias", "@prefix q: <https://example.org/ns#> .", LATER)
        .unwrap();
    let after = PrefixMap::from_store(&store).unwrap();
    assert_eq!(
        before.compact("https://example.org/ns#blockedOn"),
        "established:blockedOn"
    );
    assert_eq!(
        after.compact("https://example.org/ns#blockedOn"),
        before.compact("https://example.org/ns#blockedOn")
    );
    assert_eq!(after.json_ld_context(), before.json_ld_context());
}

#[test]
fn declarations_inside_comments_and_sparql_literals_are_not_bindings() {
    let mut store = Store::open_in_memory().unwrap();
    store
        .load_shapes(
            "test",
            r#"
        @prefix ex: <https://example.org/> .
        # @prefix q: <https://example.org/> .
        ex:shape ex:select """PREFIX p: <https://example.org/> SELECT * WHERE {}""" .
    "#,
            TS,
        )
        .unwrap();
    let prefixes = PrefixMap::from_store(&store).unwrap();
    assert_eq!(prefixes.compact("https://example.org/shape"), "ex:shape");
    assert_eq!(prefixes.expand("p:shape"), "p:shape");
    assert_eq!(prefixes.expand("q:shape"), "q:shape");
}

#[test]
fn reloading_and_removing_shapes_preserves_established_bindings() {
    let mut store = Store::open_in_memory().unwrap();
    store
        .load_shapes(
            "original",
            "@prefix established: <https://example.org/> .",
            TS,
        )
        .unwrap();
    store
        .load_shapes("original", "@prefix q: <https://example.org/> .", LATER)
        .unwrap();
    store.remove_shapes("original").unwrap();
    assert_eq!(
        PrefixMap::from_store(&store)
            .unwrap()
            .compact("https://example.org/x"),
        "established:x"
    );
}

#[test]
fn prefix_collision_is_refused_but_new_namespace_can_be_added() {
    let mut store = Store::open_in_memory().unwrap();
    store
        .load_shapes("original", "PREFIX ex: <https://example.org/>", TS)
        .unwrap();
    store
        .load_shapes(
            "later",
            "PREFIX ex: <https://other.example/> PREFIX fresh: <https://new.example/>",
            "2000-01-01T00:00:00Z",
        )
        .unwrap();
    let prefixes = PrefixMap::from_store(&store).unwrap();
    assert_eq!(prefixes.compact("https://example.org/x"), "ex:x");
    assert_eq!(
        prefixes.compact("https://other.example/x"),
        "https://other.example/x"
    );
    assert_eq!(prefixes.compact("https://new.example/x"), "fresh:x");
}

#[test]
fn bindings_survive_reopening_a_store() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("store.db");
    let before = {
        let mut store = Store::open(path.to_str().unwrap()).unwrap();
        store
            .load_shapes(
                "original",
                "@prefix established: <https://example.org/> .",
                TS,
            )
            .unwrap();
        let before = PrefixMap::from_store(&store).unwrap();
        store
            .load_shapes("alias", "@prefix q: <https://example.org/> .", LATER)
            .unwrap();
        before
    };
    let store = Store::open(path.to_str().unwrap()).unwrap();
    assert_eq!(PrefixMap::from_store(&store).unwrap(), before);
}

fn full_replay(store: &Store) -> PrefixMap {
    let mut prefixes = PrefixMap::default();
    prefixes.replay_after(store, 0).unwrap();
    prefixes
}

fn replayed_rows() -> u64 {
    super::REPLAYED_ROWS.with(std::cell::Cell::get)
}

#[test]
fn memoized_bindings_always_equal_a_full_history_replay() {
    let mut store = Store::open_in_memory().unwrap();
    let steps: [(&str, Option<&str>); 5] = [
        ("one", Some("@prefix ex: <https://example.org/> .")),
        ("two", Some("@prefix q: <https://example.org/q#> .")),
        (
            "one",
            Some(
                "@prefix ex: <https://example.org/> .\n@prefix more: <https://example.org/more#> .",
            ),
        ),
        ("two", None),
        (
            "three",
            Some(
                "@prefix alias: <https://example.org/q#> .\n@prefix z: <https://example.org/z#> .",
            ),
        ),
    ];
    for (name, turtle) in steps {
        match turtle {
            Some(turtle) => store.load_shapes(name, turtle, TS).unwrap(),
            None => assert!(store.remove_shapes(name).unwrap()),
        }
        assert_eq!(PrefixMap::from_store(&store).unwrap(), full_replay(&store));
    }
    let prefixes = PrefixMap::from_store(&store).unwrap();
    assert_eq!(prefixes.compact("https://example.org/q#x"), "q:x");
    assert_eq!(prefixes.compact("https://example.org/more#x"), "more:x");
    assert_eq!(prefixes.compact("https://example.org/z#x"), "z:x");
}

#[test]
fn unchanged_history_is_not_reparsed_and_appends_parse_only_new_rows() {
    let mut store = Store::open_in_memory().unwrap();
    store
        .load_shapes("one", "@prefix ex: <https://example.org/> .", TS)
        .unwrap();
    store
        .load_shapes("two", "@prefix q: <https://example.org/q#> .", TS)
        .unwrap();
    let first = PrefixMap::from_store(&store).unwrap();
    let before = replayed_rows();
    for _ in 0..100 {
        assert_eq!(PrefixMap::from_store(&store).unwrap(), first);
    }
    assert_eq!(
        replayed_rows(),
        before,
        "an unchanged history must not be re-read"
    );

    store
        .load_shapes("three", "@prefix z: <https://example.org/z#> .", LATER)
        .unwrap();
    let after = PrefixMap::from_store(&store).unwrap();
    assert_eq!(
        replayed_rows(),
        before + 1,
        "only the appended row is parsed"
    );
    assert_eq!(after.compact("https://example.org/z#x"), "z:x");
    assert_eq!(after, full_replay(&store));
}

#[test]
fn a_rolled_back_load_never_enters_the_memo() {
    let mut store = Store::open_in_memory().unwrap();
    store
        .load_shapes("one", "@prefix ex: <https://example.org/> .", TS)
        .unwrap();
    let committed = PrefixMap::from_store(&store).unwrap();

    store.conn.execute_batch("BEGIN").unwrap();
    store
        .load_shapes_enclosed("ghost", "@prefix ghost: <https://example.org/g#> .", LATER)
        .unwrap();
    let inside = PrefixMap::from_store(&store).unwrap();
    assert_eq!(inside.compact("https://example.org/g#x"), "ghost:x");
    store.conn.execute_batch("ROLLBACK").unwrap();

    assert_eq!(PrefixMap::from_store(&store).unwrap(), committed);
    // The next committed load can reuse the discarded rowid.
    store
        .load_shapes("real", "@prefix gee: <https://example.org/g#> .", LATER)
        .unwrap();
    let after = PrefixMap::from_store(&store).unwrap();
    assert_eq!(after.compact("https://example.org/g#x"), "gee:x");
    assert_eq!(after, full_replay(&store));
}
