//! aegis-n0wc.5: write shapes reach a graph-set file only through its owner,
//! and a fenced participant file refuses a shape-registry write on EVERY
//! path. Before this, `GraphSetOwner` had no shapes-load API, so member
//! shapes reached a set file only by a direct `Store` open, which skipped
//! the write fence: the registry write moved the head and the S1
//! expected-head guard then stranded the pending batch.
use super::*;

const SHAPES: &str = "@prefix sh: <http://www.w3.org/ns/shacl#> .
<urn:shape:item> a sh:NodeShape ; sh:targetNode <urn:item> .";
const AT: &str = "2026-11-27T12:00:00Z";

fn shapes(owner: &GraphSetOwner) -> Option<String> {
    owner.owner.read(Store::get_combined_shapes).unwrap()
}

fn plain(files: &Files, index: usize) -> Store {
    let path = files.root.join(format!("{}.db", FILES[index].0));
    Store::open(path.to_str().unwrap()).unwrap()
}

/// Leave alpha (0) and beta (1) holding a prepared intent.
fn fenced(files: &Files) {
    let (alpha, beta) = (open(files, 0), open(files, 1));
    let batch = ParticipantBatch {
        batch_id: "batch-1".into(),
        members: members(files, &[&alpha, &beta], &[0, 1], "v1"),
    };
    let error =
        as_writer(|| with_crash(CrashPoint::AfterPrepare(1), || commit(&batch))).unwrap_err();
    assert!(error.to_string().contains("injected"), "{error}");
}

#[test]
fn shapes_load_through_the_set_owner_and_read_back() {
    let temp = tempfile::tempdir().unwrap();
    let files = files(temp.path());
    let alpha = open(&files, 0);
    alpha.load_shapes("member", SHAPES, AT).unwrap();
    assert!(
        shapes(&alpha).is_some_and(|s| s.contains("urn:shape:item")),
        "the loaded shapes are not visible through the owner"
    );
}

#[test]
fn a_fenced_set_owner_refuses_a_shapes_load_and_changes_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let files = files(temp.path());
    fenced(&files);
    let head = raw_head(&files, 0);
    let alpha = open(&files, 0);
    let error = alpha.load_shapes("member", SHAPES, AT).unwrap_err();
    assert!(error.to_string().contains("participant fenced"), "{error}");
    assert_eq!(raw_head(&files, 0), head, "a refused load moved the head");
}

/// dearing's condition: the bypass must not survive beside the new API. A
/// plain `Store` open of a fenced member file can neither load nor remove
/// shapes, so no caller of `Store::load_shapes` can strand the batch.
#[test]
fn a_plain_open_of_a_fenced_member_file_cannot_change_its_shapes() {
    let temp = tempfile::tempdir().unwrap();
    let files = files(temp.path());
    {
        let alpha = open(&files, 0);
        alpha.load_shapes("member", SHAPES, AT).unwrap();
    }
    fenced(&files);
    let head = raw_head(&files, 0);
    let mut store = plain(&files, 0);
    let load = store.load_shapes("other", SHAPES, AT).unwrap_err();
    assert!(load.to_string().contains("participant fenced"), "{load}");
    let remove = store.remove_shapes("member").unwrap_err();
    assert!(
        remove.to_string().contains("participant fenced"),
        "{remove}"
    );
    assert_eq!(
        raw_head(&files, 0),
        head,
        "a refused registry write moved the head"
    );
}

/// An ordinary store with no participant tables is unaffected.
#[test]
fn an_ordinary_store_still_loads_shapes() {
    let mut store = Store::open_in_memory().unwrap();
    store.load_shapes("plain", SHAPES, AT).unwrap();
    assert!(store.get_combined_shapes().unwrap().is_some());
}

/// eph-review-83714d #3: the enclosed registry change (a schema proposal's
/// migration savepoint, a DataBook import) refuses on a fenced file too.
#[test]
fn the_enclosed_shapes_load_refuses_on_a_fenced_member_file() {
    let temp = tempfile::tempdir().unwrap();
    let files = files(temp.path());
    fenced(&files);
    let head = raw_head(&files, 0);
    let store = plain(&files, 0);
    store.conn.execute_batch("BEGIN").unwrap();
    let error = store.load_shapes_enclosed("other", SHAPES, AT).unwrap_err();
    store.conn.execute_batch("ROLLBACK").unwrap();
    assert!(error.to_string().contains("participant fenced"), "{error}");
    assert_eq!(
        raw_head(&files, 0),
        head,
        "a refused registry write moved the head"
    );
}

/// Freeze every retained registry/event value, not just the current shape view.
#[derive(Debug, PartialEq)]
struct RegistrySnapshot {
    head: i64,
    shapes: Vec<Vec<rusqlite::types::Value>>,
    events: Vec<Vec<rusqlite::types::Value>>,
}

fn registry_snapshot(files: &Files) -> RegistrySnapshot {
    let store = plain(files, 0);
    let rows = |sql: &str| {
        let mut statement = store.conn.prepare(sql).unwrap();
        let width = statement.column_count();
        statement
            .query_map([], |row| {
                (0..width)
                    .map(|i| row.get(i))
                    .collect::<rusqlite::Result<Vec<rusqlite::types::Value>>>()
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    };
    RegistrySnapshot {
        head: store.latest_tx_id().unwrap(),
        shapes: rows("SELECT * FROM shapes ORDER BY name,valid_from"),
        events: rows("SELECT * FROM events ORDER BY \"offset\""),
    }
}

fn registry_prepare_race(remove: bool) {
    let temp = tempfile::tempdir().unwrap();
    let files = files(temp.path());
    open(&files, 0).load_shapes("member", SHAPES, AT).unwrap();
    // Retain authentic, recoverable prepared records, then clear their fence.
    // Reinstating that cut below is explicit raw-SQLite fault injection: native
    // writer leases otherwise exclude an owner beside a plain Store connection.
    fenced(&files);
    {
        let (alpha, beta) = (open(&files, 0), open(&files, 1));
        assert_eq!(
            recover(&[&alpha, &beta], "batch-1").unwrap(),
            Recovery::Aborted
        );
    }
    let path = files.root.join("alpha.db");
    let (checked_tx, checked_rx) = std::sync::mpsc::channel();
    let (resume_tx, resume_rx) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        let writer = scope.spawn(move || {
            // A is a public plain Store connection, distinct from B's owners.
            let mut store = Store::open(path.to_str().unwrap()).unwrap();
            Store::with_registry_pre_begin_hook(
                move || {
                    checked_tx.send(()).unwrap();
                    resume_rx.recv_timeout(Duration::from_secs(10)).unwrap();
                },
                || {
                    if remove {
                        store.remove_shapes("member").map(|_| ())
                    } else {
                        store.load_shapes("other", SHAPES, AT)
                    }
                    .map_err(|e| e.to_string())
                },
            )
        });
        // B restores the previously retained prepared cut using raw SQLite,
        // after A's successful early check and before its BEGIN IMMEDIATE.
        // This tests SQL fence atomicity, NOT a reachable cooperative-owner race.
        checked_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        for index in 0..2 {
            let journal = if index == 0 {
                "UPDATE participant_journal SET state='preparing' WHERE batch_id='batch-1';"
            } else {
                ""
            };
            raw_exec(
                &files,
                index,
                &format!(
                    "BEGIN IMMEDIATE; UPDATE participant_intents SET state='prepared' WHERE batch_id='batch-1'; {journal} COMMIT;"
                ),
            );
            let check = plain(&files, index);
            assert!(
                check_write_fence(&check)
                    .unwrap_err()
                    .to_string()
                    .contains("participant fenced")
            );
        }
        let before = registry_snapshot(&files);
        resume_tx.send(()).unwrap();
        let outcome = writer.join().unwrap();
        assert!(
            outcome
                .as_ref()
                .is_err_and(|e| e.contains("participant fenced")),
            "registry operation passed a fence prepared between check and BEGIN: {outcome:?}"
        );
        assert_eq!(
            registry_snapshot(&files),
            before,
            "refused registry operation changed head, retained shapes or events"
        );
    });
    // A's refusal leaves the durable intent recoverable through the normal path.
    let (alpha, beta) = (open(&files, 0), open(&files, 1));
    assert_eq!(
        recover(&[&alpha, &beta], "batch-1").unwrap(),
        Recovery::Aborted
    );
    drop((alpha, beta));
    let mut store = plain(&files, 0);
    if remove {
        assert!(store.remove_shapes("member").unwrap());
        assert!(store.get_combined_shapes().unwrap().is_none());
    } else {
        store.load_shapes("other", SHAPES, AT).unwrap();
        assert!(
            store
                .list_shapes()
                .unwrap()
                .iter()
                .any(|(name, _, _)| name == "other")
        );
    }
}

#[test]
fn a_plain_shapes_load_rechecks_a_raw_fence_prepared_before_begin() {
    registry_prepare_race(false);
}

#[test]
fn a_plain_shapes_remove_rechecks_a_raw_fence_prepared_before_begin() {
    registry_prepare_race(true);
}
