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
