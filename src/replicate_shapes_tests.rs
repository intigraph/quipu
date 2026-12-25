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
    assert_eq!(rowids(&follower), [1, 2]);
    // The same table again, then one that adds a row: the held rows keep
    // their identity, so a reader replays only what was added.
    install_from(&owner(&["a", "b"]), &follower);
    assert_eq!(rowids(&follower), [1, 2]);
    install_from(&owner(&["a", "b", "c"]), &follower);
    assert_eq!(rowids(&follower), [1, 2, 3]);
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
