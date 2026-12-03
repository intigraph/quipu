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
