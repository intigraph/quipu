use super::{Change, HASHED, changed, revision};
use crate::Store;

const T: &str = "2026-01-01T00:00:00Z";

fn hashed() -> u32 {
    HASHED.with(std::cell::Cell::get)
}

#[test]
fn unchanged_table_reuses_the_revision_and_any_write_recomputes_it() {
    let mut store = Store::open_in_memory().unwrap();
    store
        .load_shapes("rules", "<urn:a> <urn:p> <urn:b> .", T)
        .unwrap();
    let first = revision(&store).unwrap();
    let start = hashed();
    assert_eq!(revision(&store).unwrap(), first);
    assert_eq!(revision(&store).unwrap(), first);
    assert_eq!(hashed(), start, "an unchanged table must reuse the hash");
    assert!(matches!(
        changed(&store, Some(&first)).unwrap(),
        Change::Same
    ));
    assert_eq!(hashed(), start, "a matching held revision loads no rows");

    // One insert recomputes.
    store
        .load_shapes("more", "<urn:c> <urn:p> <urn:d> .", "2026-01-02T00:00:00Z")
        .unwrap();
    let second = revision(&store).unwrap();
    assert_eq!(hashed(), start + 1);
    assert_ne!(second, first);
    assert!(matches!(
        changed(&store, Some(&first)).unwrap(),
        Change::New(_)
    ));

    // A close keeps the row count and highest rowid but still recomputes.
    let start = hashed();
    assert!(store.remove_shapes("more").unwrap());
    let third = revision(&store).unwrap();
    assert_eq!(hashed(), start + 1);
    assert_ne!(third, second);

    // An in-place edit with the same shape key still recomputes.
    store
        .conn
        .execute(
            "UPDATE shapes SET turtle = 'edited' WHERE name = 'rules'",
            [],
        )
        .unwrap();
    assert_ne!(revision(&store).unwrap(), third);
}

#[test]
fn another_connection_write_invalidates_the_memo() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s.db");
    let path = path.to_str().unwrap();
    let mut writer = Store::open(path).unwrap();
    writer
        .load_shapes("rules", "<urn:a> <urn:p> <urn:b> .", T)
        .unwrap();
    let reader = Store::open(path).unwrap();
    let first = revision(&reader).unwrap();
    // A same-row-count, same-rowid change from another connection.
    writer
        .conn
        .execute(
            "UPDATE shapes SET turtle = 'edited' WHERE name = 'rules'",
            [],
        )
        .unwrap();
    let second = revision(&reader).unwrap();
    assert_ne!(second, first);
    assert_eq!(second, revision(&writer).unwrap());
}

/// Install `owner`'s table on `follower` as a coverage frame does.
fn install_from(owner: &Store, follower: &Store) {
    let keys = tempfile::tempdir().unwrap();
    let key = crate::signing::SigningIdentity::load(&keys.path().join("k.pk8"), "source").unwrap();
    let mut data = serde_json::json!({ "signature": "coverage" });
    let snapshot = super::Snapshot::read(owner).unwrap();
    let revision = snapshot.revision.clone();
    super::attach(&mut data, &key, &revision, Some(snapshot));
    crate::applier::Applier::open(follower).unwrap();
    let transaction = follower.conn.unchecked_transaction().unwrap();
    let installed = super::install(follower, &data, &key.public_key_hex(), None).unwrap();
    assert_eq!(installed, Some(revision));
    transaction.commit().unwrap();
}

fn owner(prefixes: &[&str]) -> Store {
    let mut store = Store::open_in_memory().unwrap();
    for (n, prefix) in prefixes.iter().enumerate() {
        let turtle = format!("@prefix {prefix}: <urn:{prefix}:> .");
        let at = format!("2026-01-01T00:00:{n:02}Z");
        store.load_shapes("rules", &turtle, &at).unwrap();
    }
    store
}

fn rowids(store: &Store) -> Vec<i64> {
    let mut statement = store
        .conn
        .prepare("SELECT rowid FROM shapes ORDER BY rowid")
        .unwrap();
    statement
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[test]
fn an_installed_table_never_serves_the_bindings_of_the_one_it_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("follower.db");
    let path = path.to_str().unwrap();
    let follower = Store::open(path).unwrap();
    let reader = Store::open_read_only(path).unwrap();
    let compact = |iri: &str| {
        crate::compact::PrefixMap::from_store(&reader)
            .unwrap()
            .compact(iri)
    };

    install_from(&owner(&["a", "b"]), &follower);
    assert_eq!(compact("urn:b:x"), "b:x");
    let held = rowids(&follower);
    // The same table again, then one that adds a row: the held rows keep
    // their identity, so a reader replays only what was added.
    install_from(&owner(&["a", "b"]), &follower);
    assert_eq!(rowids(&follower), held);
    install_from(&owner(&["a", "b", "c"]), &follower);
    assert_eq!(rowids(&follower), [held[0], held[1], held[1] + 1]);
    assert_eq!(compact("urn:c:x"), "c:x");

    // Another history with as many rows, and the same after an empty table.
    install_from(&owner(&["d", "e", "f"]), &follower);
    assert_eq!(compact("urn:d:x"), "d:x");
    assert_eq!(compact("urn:a:x"), "urn:a:x");
    install_from(&owner(&[]), &follower);
    assert_eq!(compact("urn:d:x"), "urn:d:x");
    install_from(&owner(&["g", "h", "i"]), &follower);
    assert_eq!(compact("urn:g:x"), "g:x");
    assert_eq!(compact("urn:d:x"), "urn:d:x");
}

/// What `reader` compacts `urn:<name>:x` to, from its bindings and from a
/// replay that uses none held in memory.
fn compacted(reader: &Store, name: &str) -> (String, String) {
    let iri = format!("urn:{name}:x");
    (
        crate::compact::PrefixMap::from_store(reader)
            .unwrap()
            .compact(&iri),
        crate::compact::PrefixMap::replayed(reader).compact(&iri),
    )
}

/// `old` holds a snapshot of the first table and has not computed its bindings
/// when the table is replaced through `change`. Whichever of the two readers
/// computes first, each must get its own snapshot's bindings.
fn check_both_publication_orders(
    begin: impl Fn(&mut Store),
    change: impl Fn(&mut Store),
    first: &str,
    second: &str,
) {
    for old_publishes_first in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("follower.db");
        let path = path.to_str().unwrap();
        let mut follower = Store::open(path).unwrap();
        begin(&mut follower);
        let old = Store::open_read_only(path).unwrap();
        old.conn.execute_batch("BEGIN").unwrap();
        // Reading the row pins the WAL snapshot; nothing is published.
        assert_eq!(rowids(&old).len(), 1);

        change(&mut follower);
        let fresh = Store::open_read_only(path).unwrap();
        assert_eq!(rowids(&fresh).len(), 1);
        let check = |reader: &Store, own: &str, other: &str| {
            for (name, expected) in [(own, format!("{own}:x")), (other, format!("urn:{other}:x"))] {
                let (held, replayed) = compacted(reader, name);
                assert_eq!(held, replayed, "old first: {old_publishes_first}");
                assert_eq!(held, expected);
            }
        };
        let order = if old_publishes_first {
            [(&old, first, second), (&fresh, second, first)]
        } else {
            [(&fresh, second, first), (&old, first, second)]
        };
        for (reader, own, other) in order.into_iter().chain(order) {
            check(reader, own, other);
        }
    }
}

#[test]
fn an_unpublished_snapshot_and_a_table_installed_after_an_empty_one_stay_apart() {
    check_both_publication_orders(
        |follower| install_from(&owner(&["a"]), follower),
        |follower| {
            install_from(&owner(&[]), follower);
            install_from(&owner(&["b"]), follower);
        },
        "a",
        "b",
    );
}

#[test]
fn an_unpublished_snapshot_and_a_local_load_after_an_empty_install_stay_apart() {
    check_both_publication_orders(
        |follower| install_from(&owner(&["a"]), follower),
        |follower| {
            install_from(&owner(&[]), follower);
            follower
                .load_shapes("rules", "@prefix b: <urn:b:> .", T)
                .unwrap();
        },
        "a",
        "b",
    );
}

/// The first history is local, so its rowid is 1, as in a store that became a
/// follower later.
#[test]
fn a_local_history_and_the_one_loaded_after_an_empty_install_stay_apart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let path = path.to_str().unwrap();
    let mut store = Store::open(path).unwrap();
    store
        .load_shapes("rules", "@prefix a: <urn:a:> .", T)
        .unwrap();
    let old = Store::open_read_only(path).unwrap();
    old.conn.execute_batch("BEGIN").unwrap();
    assert_eq!(rowids(&old), [1]);
    install_from(&owner(&[]), &store);
    store
        .load_shapes("rules", "@prefix b: <urn:b:> .", T)
        .unwrap();
    assert_eq!(compacted(&old, "a"), ("a:x".into(), "a:x".into()));
    let fresh = Store::open_read_only(path).unwrap();
    assert_eq!(compacted(&fresh, "b"), ("b:x".into(), "b:x".into()));
    assert_eq!(compacted(&fresh, "a"), ("urn:a:x".into(), "urn:a:x".into()));
}

/// Row replication applies the source's row changes one by one, so it can
/// replace or remove the only version, or the text of one.
#[test]
fn an_unpublished_snapshot_and_replicated_row_changes_stay_apart() {
    use crate::store_replica::{Cell, Table, catalog, rows};
    fn shape_row(prefix: &str) -> (Table, Vec<Cell>) {
        let source = owner(&[prefix]);
        let tables = catalog::inspect(&source).unwrap();
        let table = tables.into_iter().find(|t| t.name == "shapes").unwrap();
        let columns: Vec<_> = table.columns.iter().map(|c| c.name.as_str()).collect();
        let sql = format!("SELECT {} FROM shapes", columns.join(","));
        let row = source
            .conn
            .query_row(&sql, [], |r| {
                Ok((0..table.columns.len())
                    .map(|i| Cell::from_sql(r.get_ref(i).unwrap()).unwrap())
                    .collect())
            })
            .unwrap();
        (table, row)
    }
    fn put(follower: &Store, prefix: &str) {
        let (table, row) = shape_row(prefix);
        rows::put(follower, &table, &row).unwrap();
    }
    fn begin(follower: &mut Store) {
        crate::applier::Applier::open(follower).unwrap();
        put(follower, "a");
    }
    check_both_publication_orders(begin, |follower| put(follower, "b"), "a", "b");
    check_both_publication_orders(
        begin,
        |follower| {
            let (table, row) = shape_row("a");
            let key: Vec<_> = table
                .key_indices()
                .iter()
                .map(|&i| row[i].clone())
                .collect();
            rows::delete(follower, &table, &key).unwrap();
            put(follower, "b");
        },
        "a",
        "b",
    );
}
