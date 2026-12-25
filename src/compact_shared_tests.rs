//! One replay of the shape history serves every connection to a database.
//!
//! Each render below runs inside the read snapshot that a coalesced `/query`
//! holds, on read-only connections like the ones a server pools. Counts are
//! exact: no assertion depends on time.
use super::*;
use std::sync::{Arc, Barrier};

const VERSIONS: u64 = 12;

/// A store whose shape history is mostly closed versions, each of which
/// established a prefix of its own.
struct Lab {
    _dir: tempfile::TempDir,
    path: String,
    writer: Store,
}

impl Lab {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lab.db").to_str().unwrap().to_owned();
        let mut lab = Self {
            _dir: dir,
            writer: Store::open(&path).unwrap(),
            path,
        };
        for version in 0..VERSIONS {
            lab.load(&format!("p{version}"), version);
        }
        lab
    }

    fn load(&mut self, prefix: &str, second: u64) {
        self.writer
            .load_shapes("rules", &declare(prefix), &at(second))
            .unwrap();
    }

    fn reader(&self) -> Store {
        Store::open_read_only(&self.path).unwrap()
    }
}

fn at(second: u64) -> String {
    format!("2026-09-03T00:00:{second:02}Z")
}

fn declare(prefix: &str) -> String {
    format!("@prefix {prefix}: <{}> .", namespace(prefix))
}

fn namespace(prefix: &str) -> String {
    format!("https://example.org/{prefix}#")
}

fn rows() -> u64 {
    REPLAYED_ROWS.with(std::cell::Cell::get)
}

/// Shape rows this thread parses while `work` runs, and its result.
fn counted<T>(work: impl FnOnce() -> T) -> (T, u64) {
    let before = rows();
    let out = work();
    (out, rows() - before)
}

/// The bindings one coalesced query renders with, and the rows it parsed.
fn render(reader: &Store) -> (PrefixMap, u64) {
    counted(|| {
        reader
            .query_composed_snapshot(|_, _| PrefixMap::from_store(reader).unwrap())
            .unwrap()
    })
}

fn full_replay(store: &Store) -> PrefixMap {
    PrefixMap::replayed(store)
}

fn knows(prefixes: &PrefixMap, prefix: &str) -> bool {
    prefixes.compact(&format!("{}x", namespace(prefix))) == format!("{prefix}:x")
}

#[test]
fn simultaneous_snapshot_renders_replay_the_history_once_between_them() {
    let lab = Lab::new();
    let expected = full_replay(&lab.writer);
    let start = Arc::new(Barrier::new(16));
    let threads: Vec<_> = (0..16)
        .map(|_| {
            let (reader, start) = (lab.reader(), Arc::clone(&start));
            std::thread::spawn(move || {
                start.wait();
                let (first, cold) = render(&reader);
                let (second, warm) = render(&reader);
                assert_eq!(first, second);
                // A pool's readers stay open; one closed here could be the
                // last to hold the bindings before a slow thread starts.
                (first, cold + warm, reader)
            })
        })
        .collect();
    let mut parsed = 0;
    let mut open = Vec::new();
    for thread in threads {
        let (prefixes, rows, reader) = thread.join().unwrap();
        assert_eq!(prefixes, expected);
        parsed += rows;
        open.push(reader);
    }
    assert_eq!(parsed, VERSIONS, "one replay for 32 renders on 16 readers");
}

#[test]
fn a_filled_memo_serves_every_reader_without_a_replay() {
    let lab = Lab::new();
    let warm = lab.reader();
    PrefixMap::from_store(&warm).unwrap();
    let parsed: u64 = (0..16).map(|_| render(&lab.reader()).1).sum();
    assert_eq!(parsed, 0);
}

#[test]
fn a_reader_opened_later_replays_at_most_once_in_all() {
    let mut lab = Lab::new();
    // Nothing was warmed: this reader is the first to need the bindings.
    let reader = lab.reader();
    let cold: u64 = (0..5).map(|_| render(&reader).1).sum();
    assert_eq!(cold, VERSIONS, "five renders share one replay");
    let later = lab.reader();
    assert_eq!((0..5).map(|_| render(&later).1).sum::<u64>(), 0);
    // An appended version costs its own row, once, whoever reads it first.
    lab.load("appended", 30);
    let appended: u64 = (0..3)
        .map(|_| render(&later).1 + render(&reader).1 + render(&lab.reader()).1)
        .sum();
    assert_eq!(appended, 1);
    assert!(knows(&render(&later).0, "appended"));
}

#[test]
fn a_write_during_a_fill_leaves_no_stale_bindings() {
    let mut lab = Lab::new();
    let (old, fresh) = (lab.reader(), lab.reader());
    // The fill's snapshot is pinned before the write commits, and published
    // after it.
    let before = old
        .query_composed_snapshot(|_, _| {
            lab.load("during", 30);
            let (filled, parsed) = counted(|| PrefixMap::from_store(&old).unwrap());
            assert_eq!(parsed, VERSIONS);
            assert_eq!(filled, full_replay(&old));
            assert!(!knows(&filled, "during"), "not in this snapshot");

            // Another reader already sees the write, and only parses its row.
            let (current, parsed) = render(&fresh);
            assert_eq!(parsed, 1);
            assert_eq!(current, full_replay(&fresh));
            assert!(knows(&current, "during"));

            // The older snapshot keeps its own answer, without a new replay.
            let (again, parsed) = counted(|| PrefixMap::from_store(&old).unwrap());
            assert_eq!(parsed, 0);
            assert_eq!(again, filled);
            filled
        })
        .unwrap();
    let (after, parsed) = render(&old);
    assert_eq!(parsed, 0);
    assert_ne!(after, before);
    assert!(knows(&after, "during"));
}

#[test]
fn a_write_that_lands_between_two_rows_of_a_fill_is_not_lost() {
    let mut lab = Lab::new();
    let (filling, fresh) = (lab.reader(), lab.reader());
    let path = lab.path.clone();
    // Outside a caller's snapshot: the fill must pin its own.
    shared::AFTER_ROW.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move || {
            let mut writer = Store::open(&path).unwrap();
            writer
                .load_shapes("rules", &declare("midway"), &at(30))
                .unwrap();
        }));
    });
    let filled = PrefixMap::from_store(&filling).unwrap();
    assert!(!knows(&filled, "midway"), "not in the pinned snapshot");
    for reader in [&fresh, &filling, &lab.writer] {
        let prefixes = PrefixMap::from_store(reader).unwrap();
        assert!(knows(&prefixes, "midway"));
        assert_eq!(prefixes, full_replay(reader));
    }
    lab.load("next", 31);
    assert!(knows(&render(&fresh).0, "next"));
}

#[test]
fn a_pending_write_is_visible_to_its_writer_only() {
    let mut lab = Lab::new();
    let reader = lab.reader();
    let committed = render(&reader).0;
    lab.writer.conn.execute_batch("BEGIN").unwrap();
    lab.writer
        .load_shapes_enclosed("ghost", &declare("ghost"), &at(30))
        .unwrap();
    assert!(knows(&PrefixMap::from_store(&lab.writer).unwrap(), "ghost"));
    assert_eq!(render(&reader), (committed.clone(), 0));
    lab.writer.conn.execute_batch("ROLLBACK").unwrap();
    // The next load reuses the discarded rowid.
    lab.load("real", 31);
    let (after, parsed) = render(&reader);
    assert_eq!(parsed, 1);
    assert!(knows(&after, "real") && !knows(&after, "ghost"));
}

#[test]
fn an_interrupted_replay_is_continued_and_not_repeated() {
    let lab = Lab::new();
    lab.writer
        .conn
        .execute(
            "INSERT INTO shapes(name,turtle,loaded_at,valid_from) VALUES('bad','<urn:',?1,?1)",
            [at(30)],
        )
        .unwrap();
    let attempt = |reader: Store| {
        counted(|| {
            reader
                .query_composed_snapshot(|_, _| PrefixMap::from_store(&reader).is_err())
                .unwrap()
        })
    };
    // As a server's writer does: the readers here come and go.
    lab.writer.hold_prefix_bindings();
    assert_eq!(attempt(lab.reader()), (true, VERSIONS + 1));
    assert_eq!(attempt(lab.reader()), (true, 1), "only the row that failed");
}

#[test]
fn a_cancelled_request_stops_waiting_for_another_connections_replay() {
    let lab = Lab::new();
    let filling = lab.reader();
    let waiting = lab.reader();
    let (outcome, result) = std::sync::mpsc::channel();
    let hook = Box::new(move || {
        // On the filling thread, while it holds the turn.
        let waiter = std::thread::spawn(move || {
            let signal = crate::sparql::cancellation::Cancellation::default();
            signal.cancel();
            signal.scope(|| PrefixMap::from_store(&waiting).is_err())
        });
        outcome.send(waiter.join().unwrap()).unwrap();
    });
    shared::AFTER_ROW.with(|slot| *slot.borrow_mut() = Some(hook));
    PrefixMap::from_store(&filling).unwrap();
    assert!(
        result.recv().unwrap(),
        "the waiter must not outlive its request"
    );
}

#[test]
fn databases_never_share_bindings() {
    let (mut one, mut two) = (Lab::new(), Lab::new());
    one.load("mine", 30);
    two.load("other", 30);
    let (a, b) = (render(&one.reader()).0, render(&two.reader()).0);
    assert!(knows(&a, "mine") && !knows(&a, "other"));
    assert!(knows(&b, "other") && !knows(&b, "mine"));
}

#[test]
fn an_attached_database_keeps_its_own_bindings() {
    let (main, mut pack) = (Lab::new(), Lab::new());
    pack.load("attached", 30);
    // A mounted file needs a term space of its own.
    let mounted = std::path::Path::new(&pack.path).with_file_name("mounted.db");
    pack.writer.checkpoint_wal_truncate().unwrap();
    crate::store::respace::respace_file(std::path::Path::new(&pack.path), &mounted, 7).unwrap();
    let mounted = mounted.to_str().unwrap();
    let mount = crate::store::attach::Attachment::read_only("pack", mounted);
    let composed = Store::open_read_only_with_attachments(&main.path, &[mount]).unwrap();
    let (prefixes, _) = render(&composed);
    assert_eq!(prefixes, full_replay(&main.writer));
    assert!(!knows(&prefixes, "attached"));
}

#[test]
fn a_reload_at_the_same_instant_replaces_the_bindings_of_that_version() {
    let mut lab = Lab::new();
    lab.load("before", 30);
    let (old, fresh) = (lab.reader(), lab.reader());
    old.conn.execute_batch("BEGIN").unwrap();
    assert!(knows(&PrefixMap::from_store(&old).unwrap(), "before"));
    // The newest row is deleted and another takes its place.
    lab.load("after", 30);
    for reader in [&fresh, &lab.writer] {
        let prefixes = PrefixMap::from_store(reader).unwrap();
        assert_eq!(prefixes, full_replay(reader));
        assert!(knows(&prefixes, "after") && !knows(&prefixes, "before"));
    }
    assert!(knows(&PrefixMap::from_store(&old).unwrap(), "before"));
}
