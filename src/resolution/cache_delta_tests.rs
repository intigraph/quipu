//! The delta read stays bounded, one new generation costs one catch-up, and a
//! caught-up index equals a full rebuild at the same transaction.
use super::*;
use crate::{
    resolution::{cache_counters::Lookup, observation},
    store::Datum,
    types::{Op, Value},
};
use std::{cell::RefCell, rc::Rc, sync::Barrier};

fn write(store: &mut Store, rows: &[(usize, &str, Op)]) {
    let attribute = store.intern(&format!("{}label", namespace::RDFS)).unwrap();
    let datums: Vec<Datum> = rows
        .iter()
        .map(|(n, label, op)| Datum {
            entity: store.intern(&format!("urn:test:{n}")).unwrap(),
            attribute,
            value: Value::Str((*label).into()),
            valid_from: "2026-01-01".into(),
            valid_to: None,
            op: *op,
        })
        .collect();
    store
        .transact(&datums, "2026-01-01", None, Some("delta-test"))
        .unwrap();
}

/// A replaced label: closes the old row through `retracted_tx`.
fn relabel(store: &mut Store, n: usize, label: &str) {
    crate::tool_set(
        store,
        &serde_json::json!({
            "entity": format!("urn:test:{n}"),
            "predicate": format!("{}label", namespace::RDFS),
            "value": {"str": label}
        }),
    )
    .unwrap();
}

type Change = fn(&mut Store);

fn rows(index: &LabelIndex) -> Vec<(i64, String)> {
    let mut rows: Vec<_> = index
        .entries
        .iter()
        .map(|e| (e.entity_id, e.lower.clone()))
        .collect();
    rows.sort();
    rows
}

/// The index this reader is served, and which paths answered it.
fn served(store: &Store) -> (Vec<(i64, String)>, Vec<Lookup>) {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let log = seen.clone();
    let index = observation::scoped(
        move |event| {
            if let observation::Event::Lookup(path) = event {
                log.borrow_mut().push(path);
            }
        },
        || LabelIndex::build(store).unwrap(),
    );
    let paths = seen.borrow().clone();
    (rows(&index), paths)
}

#[test]
fn the_delta_read_seeks_by_transaction_and_never_scans_the_facts() {
    let store = Store::open_in_memory().unwrap();
    for (sql, index) in changed_sql("7", 5)
        .into_iter()
        .zip(["idx_tx (tx>?)", "idx_retracted_tx (retracted_tx>?)"])
    {
        let plan: Vec<String> = store
            .conn
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .unwrap()
            .query_map([], |r| r.get(3))
            .unwrap()
            .collect::<std::result::Result<_, _>>()
            .unwrap();
        assert_eq!(plan.len(), 1, "one bounded search: {plan:?}");
        assert!(
            plan[0].starts_with("SEARCH") && plan[0].contains(index),
            "{plan:?}"
        );
    }
}

#[test]
fn concurrent_readers_after_one_write_do_one_catch_up() {
    const READERS: usize = 8;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let path = path.to_str().unwrap();
    let mut writer = Store::open(path).unwrap();
    let seed: Vec<(usize, String)> = (0..2_000).map(|n| (n, format!("Seed {n}"))).collect();
    let seed: Vec<_> = seed
        .iter()
        .map(|(n, l)| (*n, l.as_str(), Op::Assert))
        .collect();
    write(&mut writer, &seed);
    let first = Store::open_read_only(path).unwrap();
    assert!(first.prepare_resolution_index().unwrap());
    let mut readers: Vec<Store> = (0..READERS)
        .map(|_| {
            let mut reader = Store::open_read_only(path).unwrap();
            reader.adopt_read_config_from(&first);
            reader
        })
        .collect();
    for round in 0..5 {
        write(&mut writer, &[(round, "Another name", Op::Assert)]);
        relabel(&mut writer, 100 + round, "Renamed");
        let expected = rows(&LabelIndex::scan(&first).unwrap());
        let start = Barrier::new(READERS);
        let answers: Vec<_> = std::thread::scope(|scope| {
            let running: Vec<_> = readers
                .iter_mut()
                .map(|reader| {
                    let start = &start;
                    scope.spawn(move || {
                        start.wait();
                        served(reader)
                    })
                })
                .collect();
            running.into_iter().map(|t| t.join().unwrap()).collect()
        });
        let mut caught_up = 0;
        for (labels, paths) in answers {
            assert_eq!(labels, expected);
            match paths[..] {
                [Lookup::CatchUp] => caught_up += 1,
                [Lookup::Hit] => {}
                _ => panic!("no reader may rescan: {paths:?}"),
            }
        }
        assert_eq!(caught_up, 1, "round {round}");
    }
}

#[test]
fn a_caught_up_index_equals_a_full_rebuild_after_every_kind_of_change() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let mut writer = Store::open(path.to_str().unwrap()).unwrap();
    write(
        &mut writer,
        &[
            (1, "Alice", Op::Assert),
            (2, "Bob", Op::Assert),
            (3, "Carol", Op::Assert),
        ],
    );
    let reader = Store::open_read_only(path.to_str().unwrap()).unwrap();
    assert!(reader.prepare_resolution_index().unwrap());
    let changes: [(&str, Change); 6] = [
        ("add", |s| write(s, &[(4, "Dave", Op::Assert)])),
        ("second label", |s| write(s, &[(1, "Alicia", Op::Assert)])),
        ("retract", |s| write(s, &[(2, "Bob", Op::Retract)])),
        ("change", |s| relabel(s, 3, "Caroline")),
        ("re-add", |s| write(s, &[(2, "Bob", Op::Assert)])),
        ("several commits", |s| {
            write(s, &[(5, "Eve", Op::Assert), (4, "Dave", Op::Retract)]);
            relabel(s, 5, "Eva");
            write(s, &[(6, "Frank", Op::Assert)]);
        }),
    ];
    for (kind, change) in changes {
        let before = rows(&LabelIndex::scan(&reader).unwrap());
        change(&mut writer);
        let (labels, paths) = served(&reader);
        assert_eq!(paths, [Lookup::CatchUp], "{kind}");
        assert_eq!(
            labels,
            rows(&LabelIndex::scan(&reader).unwrap()),
            "{kind}: caught up equals rebuilt"
        );
        assert_ne!(labels, before, "{kind}: the change is visible");
    }
}
