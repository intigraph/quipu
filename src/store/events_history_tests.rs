use crate::Store;

const OLD: &str = "2020-01-01T00:00:00Z";
const CUTOFF: &str = "2026-07-01T00:00:00Z";
const LAPSE: &str = "entity.lapsed";

fn lapse() -> Vec<String> {
    vec![LAPSE.to_string()]
}

/// Append one ROOT event of `kind` stamped `ts` and return its offset.
fn append(store: &Store, kind: &str, ts: &str) -> i64 {
    store
        .conn
        .execute(
            "INSERT INTO events (type, ts, subject, group_id, tx_id, payload) \
             VALUES (?1, ?2, 'urn:test:s', NULL, 1, '{}')",
            [kind, ts],
        )
        .unwrap();
    store.conn.last_insert_rowid()
}

fn lost(store: &Store, since: i64, types: Option<&[String]>) -> bool {
    since < store.root_events_pruned_through(types).unwrap()
}

/// The item's model: since = 1, no consumer, offset 2 pruned, lapse 3 kept.
/// The retained rows are identical; only the watermark tells them apart.
fn model(pruned_kind: &str) -> Store {
    let store = Store::open_in_memory().unwrap();
    append(&store, "entity.added", OLD);
    append(&store, pruned_kind, OLD);
    append(&store, LAPSE, "2026-12-01T00:00:00Z");
    store.prune_events(CUTOFF).unwrap();
    let kept = store.events_after(1, 10, Some(&lapse()), None).unwrap();
    assert_eq!(kept.iter().map(|r| r.offset).collect::<Vec<_>>(), [3]);
    store
}

#[test]
fn a_pruned_matching_event_is_reported_lost() {
    let store = model(LAPSE);
    assert_eq!(store.root_events_pruned_through(Some(&lapse())).unwrap(), 2);
    assert!(lost(&store, 1, Some(&lapse())));
    // A cursor past the deleted lapse lost nothing.
    assert!(!lost(&store, 2, Some(&lapse())));
}

#[test]
fn a_pruned_unrelated_event_is_a_legal_filter_gap() {
    let store = model("entity.updated");
    assert_eq!(store.root_events_pruned_through(Some(&lapse())).unwrap(), 0);
    assert!(!lost(&store, 1, Some(&lapse())));
    // Unfiltered, the same gap is lost history.
    assert!(lost(&store, 1, None));
    assert!(lost(&store, 1, Some(&[])));
}

#[test]
fn mixed_filters_report_loss_regardless_of_order_or_duplicates() {
    let store = Store::open_in_memory().unwrap();
    let since = 0;
    append(&store, LAPSE, OLD);
    let retained = ["entity.added", "entity.updated"];
    let offsets = retained.map(|kind| append(&store, kind, "2026-12-01T00:00:00Z"));
    assert_eq!(store.prune_events(CUTOFF).unwrap(), 1);

    let disjoint = retained.map(String::from);
    let kept = store
        .events_after(since, 10, Some(&disjoint), None)
        .unwrap();
    assert_eq!(kept.iter().map(|r| r.offset).collect::<Vec<_>>(), offsets);

    let mut mixed = [LAPSE, LAPSE, retained[0], retained[1]].map(String::from);
    assert!(lost(&store, since, Some(&mixed)));
    mixed.reverse();
    assert!(lost(&store, since, Some(&mixed)));
    assert!(!lost(&store, since, Some(&disjoint)));
}

#[test]
fn no_prune_reports_no_loss() {
    let store = Store::open_in_memory().unwrap();
    for _ in 0..3 {
        append(&store, LAPSE, OLD);
    }
    assert_eq!(store.root_events_pruned_through(None).unwrap(), 0);
    assert!(!lost(&store, 0, Some(&lapse())));
}

#[test]
fn empty_retained_history_still_reports_loss() {
    let store = Store::open_in_memory().unwrap();
    for _ in 0..3 {
        append(&store, LAPSE, OLD);
    }
    store.prune_events(CUTOFF).unwrap();
    assert!(store.events_after(0, 10, None, None).unwrap().is_empty());
    assert!(lost(&store, 0, Some(&lapse())));
    assert!(lost(&store, 2, Some(&lapse())));
    assert!(!lost(&store, 3, Some(&lapse())));
}

#[test]
fn the_watermark_moves_with_any_delete_and_never_backwards() {
    let store = Store::open_in_memory().unwrap();
    let a = append(&store, LAPSE, OLD);
    let b = append(&store, LAPSE, OLD);
    // A delete outside the retention path is recorded too.
    store
        .conn
        .execute("DELETE FROM events WHERE \"offset\" = ?1", [b])
        .unwrap();
    store
        .conn
        .execute("DELETE FROM events WHERE \"offset\" = ?1", [a])
        .unwrap();
    assert_eq!(store.root_events_pruned_through(None).unwrap(), b);
}

#[test]
fn the_watermark_survives_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("q.db");
    let path = path.to_str().unwrap();
    {
        let store = Store::open(path).unwrap();
        append(&store, "entity.added", OLD);
        append(&store, LAPSE, OLD);
        append(&store, LAPSE, "2026-12-01T00:00:00Z");
        store.prune_events(CUTOFF).unwrap();
    }
    let store = Store::open(path).unwrap();
    assert_eq!(store.root_events_pruned_through(Some(&lapse())).unwrap(), 2);
    assert!(lost(&store, 1, Some(&lapse())));
}

/// Rows deleted before the trigger existed: which types went is unknown, so
/// every cursor below the highest assigned offset fails safe.
#[test]
fn deletions_before_the_watermark_existed_fail_safe() {
    let store = Store::open_in_memory().unwrap();
    append(&store, "entity.added", OLD);
    append(&store, LAPSE, "2026-12-01T00:00:00Z");
    store
        .conn
        .execute_batch(
            "DROP TRIGGER events_prune_floor; DROP TABLE event_prune_floor; \
             DROP TABLE event_history_floor; DELETE FROM events WHERE \"offset\" = 1;",
        )
        .unwrap();
    // Unmigrated (a read-only handle on an old store): the seed rule applies.
    assert!(lost(&store, 1, Some(&lapse())));
    Store::migrate_event_prune_floor(&store.conn).unwrap();
    assert_eq!(store.root_events_pruned_through(Some(&lapse())).unwrap(), 2);
    assert!(lost(&store, 0, Some(&lapse())));
    assert!(!lost(&store, 2, Some(&lapse())));
}

#[test]
fn an_upgraded_log_that_lost_nothing_starts_clean() {
    let store = Store::open_in_memory().unwrap();
    append(&store, "entity.added", OLD);
    append(&store, LAPSE, OLD);
    store
        .conn
        .execute_batch("DELETE FROM event_history_floor;")
        .unwrap();
    Store::migrate_event_prune_floor(&store.conn).unwrap();
    assert_eq!(store.root_events_pruned_through(None).unwrap(), 0);
}
