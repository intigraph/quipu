//! A reader that waited for its turn is still served its own generation.
use super::*;
use crate::types::{Op, Value};

fn write(store: &mut Store, name: &str) {
    let datum = Datum {
        entity: store.intern(&format!("urn:test:{name}")).unwrap(),
        attribute: store.intern(&format!("{}label", namespace::RDFS)).unwrap(),
        value: Value::Str(name.into()),
        valid_from: "2026-01-01".into(),
        valid_to: None,
        op: Op::Assert,
    };
    store
        .transact(&[datum], "2026-01-01", None, Some("turn-test"))
        .unwrap();
}

fn names(index: &LabelIndex) -> Vec<&str> {
    index.entries.iter().map(|e| e.lower.as_str()).collect()
}

#[test]
fn a_pinned_reader_keeps_its_generation_when_the_snapshot_moves_past_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let path = path.to_str().unwrap();
    let mut writer = Store::open(path).unwrap();
    write(&mut writer, "alice");
    let shared = Store::open_read_only(path).unwrap();
    assert!(shared.prepare_resolution_index().unwrap());
    let mut pinned = Store::open_read_only(path).unwrap();
    pinned.adopt_read_config_from(&shared);
    write(&mut writer, "bob");
    pinned.conn.execute_batch("BEGIN").unwrap();
    // What the pinned reader holds when it starts to wait.
    let key = Key::of(&pinned).unwrap();
    let held = pinned.resolution_cache.snapshot().unwrap();
    assert!(held.0.behind(&key));
    // Another reader takes the turn first, one commit further on.
    write(&mut writer, "carol");
    assert_eq!(names(&get(&shared).unwrap()), ["alice", "bob", "carol"]);
    let latest = resident_generation(&shared).unwrap();
    assert!(latest > key.tx);

    let (index, how) = current(&pinned, held, key).unwrap().unwrap();
    assert_eq!(how, Lookup::CatchUp);
    assert_eq!(names(&index), ["alice", "bob"], "carol is not visible here");
    assert_eq!(
        resident_generation(&shared),
        Some(latest),
        "an older generation never replaces a newer one"
    );
}

#[test]
fn a_reader_that_waited_is_served_the_generation_published_meanwhile() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let path = path.to_str().unwrap();
    let mut writer = Store::open(path).unwrap();
    write(&mut writer, "alice");
    let shared = Store::open_read_only(path).unwrap();
    assert!(shared.prepare_resolution_index().unwrap());
    let mut waiting = Store::open_read_only(path).unwrap();
    waiting.adopt_read_config_from(&shared);
    write(&mut writer, "bob");
    let key = Key::of(&waiting).unwrap();
    let held = waiting.resolution_cache.snapshot().unwrap();
    write(&mut writer, "carol");
    get(&shared).unwrap();

    let (index, how) = current(&waiting, held, key).unwrap().unwrap();
    assert_eq!(how, Lookup::Hit, "the delta is not read twice");
    assert_eq!(names(&index), ["alice", "bob", "carol"]);
}
