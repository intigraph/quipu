use super::*;
use crate::store::{
    Datum,
    changes::{Capture, TermScope, member::MemberSpec},
};
use crate::types::{Op, Value as FactValue};

const GRAPH: &str = "urn:test:member";
const OTHER: &str = "urn:test:unrelated";
const AT: &str = "2026-01-01T00:00:00Z";

fn write(store: &mut Store, graph: i64, name: &str) -> Result<i64> {
    let datum = Datum {
        entity: store.intern(name)?,
        attribute: store.intern("urn:test:p")?,
        value: FactValue::Str("yes".into()),
        valid_from: AT.into(),
        valid_to: None,
        op: Op::Assert,
    };
    store.transact_to_graph(&[datum], AT, None, None, graph)
}

fn stable(page: &crate::store::changes::ChangePage) -> Value {
    let mut json = page.to_json();
    json.as_object_mut().unwrap().remove("watermark_tx");
    json.as_object_mut().unwrap().remove("watermark_timestamp");
    json
}

#[test]
fn member_boundary_scopes_restart_and_file_epoch() {
    let mut store = Store::open_in_memory().unwrap();
    let graph = store.graph_create(GRAPH).unwrap();
    let other = store.graph_create(OTHER).unwrap();
    write(&mut store, 0, "urn:root").unwrap();
    write(&mut store, other, "urn:other").unwrap();
    let old = write(&mut store, graph, "urn:before").unwrap();
    let root = stable(
        &store
            .changes_after(0, 100, Capture::NewValues, Some(0))
            .unwrap(),
    );
    let unrelated = stable(
        &store
            .changes_after(0, 100, Capture::NewValues, Some(other))
            .unwrap(),
    );
    let epoch = store.log_epoch().unwrap();
    let (_, boundary) = store
        .with_member_migration(GRAPH, 2, "cutover", AT, |s| write(s, graph, "urn:crossing"))
        .unwrap();
    let error = store
        .changes_after(old, 100, Capture::NewValues, Some(graph))
        .unwrap_err();
    let Error::MemberMigrationBoundary {
        boundary: got,
        all_graphs,
    } = error
    else {
        panic!()
    };
    assert_eq!(got, boundary);
    assert!(!all_graphs);
    assert_eq!(got.refusal(false)["code"], "member_migration_boundary");
    assert_eq!(got.refusal(false)["restart"]["since"], boundary.restart_tx);
    assert_eq!(store.log_epoch().unwrap(), epoch);
    assert_eq!(
        root,
        stable(
            &store
                .changes_after(0, 100, Capture::NewValues, Some(0))
                .unwrap()
        )
    );
    assert_eq!(
        unrelated,
        stable(
            &store
                .changes_after(0, 100, Capture::NewValues, Some(other))
                .unwrap()
        )
    );
    assert!(
        store
            .changes_in_graphs(old, 10, Capture::NewValues, &[graph, other])
            .is_err()
    );
    assert!(
        store
            .changes_in_graphs(old, 10, Capture::NewValues, &[0, other])
            .is_ok()
    );
    assert!(
        store
            .changes_in_graphs(0, 10, Capture::NewValues, &[])
            .is_ok()
    );
    let spec = MemberSpec::parse("<urn:test:p> \"yes\"").unwrap();
    let member = store.member_condition(&spec).unwrap().unwrap();
    assert!(matches!(
        store.changes_after_member(
            old,
            10,
            Capture::NewValues,
            Some(graph),
            &TermScope::default(),
            &member
        ),
        Err(Error::MemberMigrationBoundary { .. })
    ));
    let later = write(&mut store, graph, "urn:after").unwrap();
    let page = store
        .changes_after(boundary.restart_tx, 100, Capture::NewValues, Some(graph))
        .unwrap();
    assert_eq!(page.next_tx, later);
    assert_eq!(page.records.len(), 1);
    assert_eq!(page.records[0]["entity"], "urn:after");
    // Even a cursor inside a multi-transaction crossing must restart.
    assert!(
        store
            .changes_after(boundary.boundary_tx, 100, Capture::NewValues, Some(graph))
            .is_err()
    );
}

#[test]
fn all_graph_pages_refuse_only_the_interval_that_spans_a_boundary() {
    let mut store = Store::open_in_memory().unwrap();
    let graph = store.graph_create(GRAPH).unwrap();
    let first = write(&mut store, 0, "urn:first").unwrap();
    let (_, boundary) = store
        .with_member_migration(GRAPH, 1, "cutover", AT, |s| write(s, graph, "urn:moved"))
        .unwrap();
    assert_eq!(
        store
            .changes_after(0, 1, Capture::NewValues, None)
            .unwrap()
            .next_tx,
        first
    );
    let error = store
        .changes_after(first, 1, Capture::NewValues, None)
        .unwrap_err();
    assert!(matches!(
        error,
        Error::MemberMigrationBoundary {
            all_graphs: true,
            ..
        }
    ));
    assert!(
        store
            .changes_after(boundary.restart_tx, 10, Capture::NewValues, None)
            .is_ok()
    );
}

#[test]
fn rollback_discards_crossing_and_boundary_and_rejects_nonadvancing_generation() {
    let mut store = Store::open_in_memory().unwrap();
    let graph = store.graph_create(GRAPH).unwrap();
    let before = store.latest_tx_id().unwrap();
    let result = store.with_member_migration(GRAPH, 1, "cutover", AT, |s| {
        write(s, graph, "urn:rolled-back")?;
        Err::<(), _>(Error::Store("injected failure".into()))
    });
    assert!(result.is_err());
    assert_eq!(store.latest_tx_id().unwrap(), before);
    assert!(store.member_migration_boundaries().unwrap().is_empty());
    store
        .with_member_migration(GRAPH, 1, "cutover", AT, |_| Ok(()))
        .unwrap();
    let before = store.latest_tx_id().unwrap();
    assert!(
        store
            .with_member_migration(GRAPH, 1, "cutover", AT, |s| {
                write(s, graph, "urn:duplicate-generation")
            })
            .is_err()
    );
    assert_eq!(store.latest_tx_id().unwrap(), before);
}

#[test]
fn crash_writer() {
    let Ok(path) = std::env::var("QUIPU_BOUNDARY_CRASH_DB") else {
        return;
    };
    let mut store = Store::open(&path).unwrap();
    let graph = store.committed_graph_id(GRAPH).unwrap().unwrap();
    store.conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    store
        .with_member_migration(GRAPH, 1, "cutover", AT, |s| {
            write(s, graph, "urn:crash-crossing")
        })
        .unwrap();
    // Bypass destructors: SQLite must recover the uncommitted outer transaction.
    std::process::exit(0);
}

#[test]
fn crash_and_reopen_leaves_neither_then_success_leaves_both() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("boundary.db");
    let before;
    {
        let store = Store::open(path.to_str().unwrap()).unwrap();
        store.graph_create(GRAPH).unwrap();
        before = store.latest_tx_id().unwrap();
    }
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "store::member_boundary::tests::crash_writer",
            "--nocapture",
        ])
        .env("QUIPU_BOUNDARY_CRASH_DB", &path)
        .status()
        .unwrap();
    assert!(status.success());
    {
        let mut store = Store::open(path.to_str().unwrap()).unwrap();
        assert_eq!(store.latest_tx_id().unwrap(), before);
        assert!(store.member_migration_boundaries().unwrap().is_empty());
        let graph = store.committed_graph_id(GRAPH).unwrap().unwrap();
        store
            .with_member_migration(GRAPH, 1, "cutover", AT, |s| {
                write(s, graph, "urn:committed-crossing")
            })
            .unwrap();
    }
    let store = Store::open_read_only(path.to_str().unwrap()).unwrap();
    let boundary = &store.member_migration_boundaries().unwrap()[0];
    assert!(boundary.restart_tx > before);
    let graph = store.lookup(GRAPH).unwrap().unwrap();
    let page = store
        .changes_after(boundary.restart_tx, 100, Capture::NewValues, Some(graph))
        .unwrap();
    assert!(page.records.is_empty());
    assert!(store.lookup("urn:committed-crossing").unwrap().is_some());
}
