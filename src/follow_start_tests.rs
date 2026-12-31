//! A follower started from a backup, on small disposable stores. The source
//! holds an old retraction the change feed refuses, as a store from before the
//! close was recorded does.
use std::cell::RefCell;
use std::io::BufRead;
use std::rc::Rc;

use serde_json::{Value as Json, json};

use super::*;
use crate::applier::live_digest;
use crate::follow::{Follower, Halt, Pace, SourceRefused};
use crate::follow_ready::{Readiness, readiness};
use crate::store::changes::Capture;
use crate::store::{AsOf, Datum};
use crate::types::{Op, Value};

const PACE: Pace = Pace {
    page_txs: 2,
    page_gap_ms: 0,
};
/// The transaction whose retraction the feed refuses.
const UNSERVABLE: i64 = 3;

fn write(store: &mut Store, graph: &str, entity: &str, value: &str, op: Op, at: &str) -> i64 {
    let datum = Datum {
        entity: store.intern(entity).unwrap(),
        attribute: store.intern("urn:p:title").unwrap(),
        value: Value::Str(value.into()),
        valid_from: at.into(),
        valid_to: None,
        op,
    };
    if graph == "ROOT" {
        return store.transact(&[datum], at, Some("writer"), None).unwrap();
    }
    let g = store.graph_create(graph).unwrap();
    store
        .transact_to_graph(&[datum], at, Some("writer"), None, g)
        .unwrap()
}

/// Lose the recorded close of what `tx` retracted, as old stores did.
fn forget_close(store: &Store, tx: i64) {
    let changed = store
        .conn
        .execute(
            "UPDATE facts SET retracted_tx = NULL WHERE op = 1 AND retracted_tx = ?1",
            [tx],
        )
        .unwrap();
    assert_eq!(changed, 1);
}

/// The live source: a real store behind the feed trait, mapped to the same
/// refusal the HTTP feed makes of a 400.
#[derive(Clone)]
struct Live(Rc<RefCell<Store>>);

impl Live {
    fn page_json(&self, since: i64, limit: usize) -> std::io::Result<String> {
        self.0
            .borrow()
            .changes_after(since, limit, Capture::OldAndNewValues, None)
            .map(|page| page.to_json().to_string())
            .map_err(|e| std::io::Error::other(SourceRefused(e.to_string())))
    }
}

impl Feed for Live {
    fn page(&mut self, since: i64, limit: usize) -> std::io::Result<String> {
        self.page_json(since, limit)
    }

    /// One transaction a frame; a refusal is the source's bare error frame.
    fn stream(&mut self, since: i64) -> std::io::Result<Box<dyn BufRead>> {
        let (mut cursor, mut text) = (since, String::new());
        loop {
            let Ok(data) = self.page_json(cursor, 1) else {
                text.push_str("event: quipu.error\ndata: feed read refused\n\n");
                break;
            };
            let page: Json = serde_json::from_str(&data).unwrap();
            if page["records"].as_array().unwrap().is_empty() {
                break;
            }
            text.push_str(&format!("event: quipu.changes\ndata: {data}\n\n"));
            cursor = page["next_tx"].as_i64().unwrap();
        }
        Ok(Box::new(std::io::Cursor::new(text.into_bytes())))
    }
}

/// A feed that answers every page the same way.
struct Fixed(fn() -> std::io::Result<String>);
impl Feed for Fixed {
    fn page(&mut self, _: i64, _: usize) -> std::io::Result<String> {
        (self.0)()
    }
    fn stream(&mut self, _: i64) -> std::io::Result<Box<dyn BufRead>> {
        unreachable!("a start never opens the stream")
    }
}

struct Lab {
    dir: tempfile::TempDir,
    live: Live,
}

impl Lab {
    fn new() -> Self {
        Self::over(Store::open_in_memory().unwrap())
    }

    fn over(mut s: Store) -> Self {
        write(&mut s, "ROOT", "urn:e:1", "old", Op::Assert, "2024-01-01");
        write(
            &mut s,
            "urn:g:a",
            "urn:e:2",
            "kept",
            Op::Assert,
            "2024-01-02",
        );
        let bad = write(&mut s, "ROOT", "urn:e:1", "old", Op::Retract, "2024-01-03");
        assert_eq!(bad, UNSERVABLE);
        forget_close(&s, bad);
        write(
            &mut s,
            "urn:g:a",
            "urn:e:3",
            "gone",
            Op::Assert,
            "2024-01-04",
        );
        write(
            &mut s,
            "urn:g:a",
            "urn:e:3",
            "gone",
            Op::Retract,
            "2024-01-05",
        );
        write(&mut s, "ROOT", "urn:e:4", "last", Op::Assert, "2024-01-06");
        Self {
            dir: tempfile::tempdir().unwrap(),
            live: Live(Rc::new(RefCell::new(s))),
        }
    }

    fn path(&self, name: &str) -> String {
        self.dir.path().join(name).to_str().unwrap().to_owned()
    }

    fn tx(&self) -> i64 {
        self.live.0.borrow().latest_tx_id().unwrap()
    }

    /// A backup file and the receipt that is true for it.
    fn backup(&self) -> (String, Json) {
        let path = self.path("backup.db");
        let source = self.live.0.borrow();
        source.conn.execute("VACUUM INTO ?1", [&path]).unwrap();
        let receipt = json!({
            "schema": RECEIPT_SCHEMA,
            "sha256": file_sha256(Path::new(&path)).unwrap(),
            "integrity_check": "ok",
            "store_id": source.store_id().unwrap(),
            "log_epoch": source.log_epoch().unwrap(),
            "latest_tx": source.latest_tx_id().unwrap(),
        });
        (path, receipt)
    }

    fn receipt(&self, receipt: &Json) -> String {
        let path = self.path("receipt.json");
        fs::write(&path, receipt.to_string()).unwrap();
        path
    }

    fn start(&self, target: &str) -> Outcome<Started> {
        let (backup, receipt) = self.backup();
        start(
            target,
            &backup,
            &self.receipt(&receipt),
            &mut self.live.clone(),
        )
    }

    /// Change the backup file itself, and its receipt with it, so that only
    /// the check under test can refuse.
    fn altered(&self, sql: &str) -> (String, Json) {
        let (backup, mut receipt) = self.backup();
        let conn = Connection::open(&backup).unwrap();
        conn.execute_batch(sql).unwrap();
        drop(conn);
        receipt["sha256"] = json!(file_sha256(Path::new(&backup)).unwrap());
        (backup, receipt)
    }

    fn files(&self) -> Vec<(String, Vec<u8>)> {
        let mut files: Vec<_> = fs::read_dir(self.dir.path())
            .unwrap()
            .map(|e| {
                let path = e.unwrap().path();
                let bytes = fs::read(&path).unwrap_or_default();
                (path.to_str().unwrap().to_owned(), bytes)
            })
            .collect();
        files.sort();
        files
    }

    /// The start is refused with `why` and changes no file.
    fn refuses(&self, target: &str, backup: &str, receipt: &Json, feed: &mut impl Feed, why: &str) {
        let receipt = self.receipt(receipt);
        let before = self.files();
        match start(target, backup, &receipt, feed) {
            Err(StartError::Refused(reason)) => assert!(reason.contains(why), "{why}: {reason}"),
            other => panic!("{why}: {other:?}"),
        }
        assert!(self.files() == before, "{why}: a refusal changed a file");
    }
}

/// Every row of the log up to `tx`, by meaning, with its transaction.
fn history(store: &Store, tx: i64) -> Vec<String> {
    let mut stmt = store
        .conn
        .prepare(
            "SELECT e, a, v, g, tx, valid_from, valid_to, op, retracted_tx \
             FROM facts WHERE tx <= ?1 ORDER BY rowid",
        )
        .unwrap();
    let rows = stmt
        .query_map([tx], |r| {
            let ids: (i64, i64, i64) = (r.get(0)?, r.get(1)?, r.get(3)?);
            let rest: (i64, String, Option<String>, i64, Option<i64>) =
                (r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?);
            Ok((ids, r.get::<_, Vec<u8>>(2)?, rest))
        })
        .unwrap();
    rows.map(|row| {
        let ((e, a, g), v, rest) = row.unwrap();
        let graph = if g == 0 {
            "ROOT".into()
        } else {
            store.resolve(g).unwrap()
        };
        let (e, a) = (store.resolve(e).unwrap(), store.resolve(a).unwrap());
        format!("{graph} {e} {a} {v:?} {rest:?}")
    })
    .collect()
}

/// The log without the close the applier repeats on its own retraction rows
/// after `cut`; every follower does that, and no read uses it.
fn applied(store: &Store, cut: i64) -> Vec<(i64, String)> {
    let mut stmt = store
        .conn
        .prepare(
            "SELECT tx, e || ' ' || a || ' ' || hex(v) || ' ' || op || ' ' || valid_from || ' ' \
             || COALESCE(retracted_tx, '-') || ' ' \
             || CASE WHEN op = 0 AND tx > ?1 THEN '' ELSE COALESCE(valid_to, '-') END \
             FROM facts ORDER BY rowid",
        )
        .unwrap();
    stmt.query_map([cut], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

/// ROOT as it was at transaction `tx`.
fn root_at(store: &Store, tx: i64) -> Vec<String> {
    let as_of = AsOf {
        tx: Some(tx),
        valid_at: None,
    };
    let facts = store.facts_as_of(&as_of).unwrap();
    facts
        .iter()
        .map(|f| format!("{} {:?}", store.resolve(f.entity).unwrap(), f.value))
        .collect()
}

fn graphs(store: &Store) -> Vec<(String, String)> {
    store
        .conn
        .prepare("SELECT t.iri, g.class FROM graphs g JOIN terms t ON t.id = g.g ORDER BY t.iri")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[test]
fn an_unservable_old_retraction_blocks_an_empty_start_but_not_a_start_from_a_backup() {
    let lab = Lab::new();
    // From nothing: refused at the old retraction, as before, now with the
    // source's reason instead of a retry for ever.
    let mut empty = Store::open_in_memory().unwrap();
    let mut follower = Follower::open(&mut empty, lab.live.clone()).unwrap();
    let halt = follower.bootstrap(PACE, &mut |_| {}).unwrap_err();
    let want = format!("retraction in tx {UNSERVABLE} has no unambiguous valid-time close");
    assert!(
        matches!(&halt, Halt::Refused(r) if r.contains(&want)),
        "{halt:?}"
    );
    assert!(follower.cursor() < UNSERVABLE);

    let target = lab.path("follower.db");
    let started = lab.start(&target).unwrap();
    let cut = lab.tx();
    assert_eq!(started.source_tx, cut);
    assert!(started.graphs_elsewhere.is_empty());
    let source = lab.live.0.clone();
    let expected = source.borrow().store_id().unwrap();
    let mut replica = Store::open(&target).unwrap();
    assert_eq!(history(&replica, cut), history(&source.borrow(), cut));
    assert_eq!(graphs(&replica), graphs(&source.borrow()));
    // Complete at the cut, but not confirmed against the live source yet.
    assert!(matches!(
        readiness(&replica, Some(&expected)).unwrap(),
        Readiness::NotReady { .. }
    ));

    // New commits, among them a retraction of a fact the backup brought and a
    // graph it did not have.
    {
        let mut s = source.borrow_mut();
        write(
            &mut s,
            "urn:g:a",
            "urn:e:2",
            "kept",
            Op::Retract,
            "2024-02-01",
        );
        write(
            &mut s,
            "urn:g:new",
            "urn:e:5",
            "paged",
            Op::Assert,
            "2024-02-02",
        );
        write(&mut s, "ROOT", "urn:e:6", "paged", Op::Assert, "2024-02-03");
    }
    let mut follower = Follower::open(&mut replica, lab.live.clone()).unwrap();
    assert_eq!(follower.cursor(), cut);
    follower.bootstrap(PACE, &mut |_| {}).unwrap();
    write(
        &mut source.borrow_mut(),
        "ROOT",
        "urn:e:4",
        "last",
        Op::Retract,
        "2024-02-04",
    );
    follower.tail_once(None).unwrap();
    let head = lab.tx();
    assert_eq!(follower.cursor(), head);
    drop(follower);
    drop(replica);

    let replica = Store::open(&target).unwrap();
    let source = source.borrow();
    assert_eq!(live_digest(&replica), live_digest(&source));
    assert_eq!(graphs(&replica), graphs(&source));
    // Older transactions still read as they did at the source, including one
    // from before the unservable retraction and one closed after the backup.
    for tx in 1..=head {
        assert_eq!(root_at(&replica, tx), root_at(&source, tx), "at {tx}");
    }
    assert_eq!(history(&replica, cut), history(&source, cut));
    assert_eq!(applied(&replica, cut), applied(&source, cut));
    assert!(matches!(
        readiness(&replica, Some(&expected)).unwrap(),
        Readiness::Ready { source_tx, .. } if source_tx == head
    ));
}

#[test]
fn a_receipt_that_is_incomplete_or_untrue_is_refused() {
    let lab = Lab::new();
    let target = lab.path("follower.db");
    let (backup, good) = lab.backup();
    let mut live = lab.live.clone();
    for (name, _) in good.as_object().unwrap() {
        for absent in [None, Some(Json::Null), Some(json!("")), Some(json!([]))] {
            let mut receipt = good.clone();
            match absent {
                None => drop(receipt.as_object_mut().unwrap().remove(name)),
                Some(value) => receipt[name] = value,
            }
            let why = format!("does not state {name}");
            lab.refuses(&target, &backup, &receipt, &mut live, &why);
        }
    }
    let zeros = "0".repeat(64);
    let tx = lab.tx();
    for (name, value, why) in [
        (
            "schema",
            json!("quipu-backup-receipt/v2"),
            "not \"quipu-backup-receipt/v1\"",
        ),
        (
            "integrity_check",
            json!("*** in database main ***"),
            "integrity check was",
        ),
        (
            "integrity_check",
            json!(true),
            "does not state integrity_check",
        ),
        ("sha256", json!("abc"), "64 hexadecimal digits"),
        ("sha256", json!(zeros), "the receipt states"),
        ("store_id", json!("urn:uuid:other"), "the source is store"),
        ("log_epoch", json!("urn:uuid:other"), "Take a new backup"),
        ("latest_tx", json!(tx - 1), "the backup is store"),
        ("latest_tx", json!(tx + 1), "the source is only at"),
        ("latest_tx", json!(tx.to_string()), "as an integer"),
    ] {
        let mut receipt = good.clone();
        receipt[name] = value;
        lab.refuses(&target, &backup, &receipt, &mut live, why);
    }
    lab.refuses(
        &target,
        &backup,
        &json!([]),
        &mut live,
        "does not state schema",
    );
    // The control: the same files with the true receipt start.
    let receipt = lab.receipt(&good);
    start(&target, &backup, &receipt, &mut live).unwrap();
}

#[test]
fn the_live_source_must_be_the_backups_store_epoch_and_history() {
    let lab = Lab::new();
    let target = lab.path("follower.db");
    let (backup, good) = lab.backup();
    // Another store behind the address.
    let mut other = Lab::new().live;
    lab.refuses(&target, &backup, &good, &mut other, "the source is store");
    // The source moved back: the same store and epoch, shorter than the backup.
    let page = |watermark: i64| {
        let mut page = good.clone();
        page["source"] = json!({"store_id": good["store_id"], "log_epoch": good["log_epoch"]});
        page["watermark_tx"] = json!(watermark);
        page.to_string()
    };
    struct Page(String);
    impl Feed for Page {
        fn page(&mut self, _: i64, _: usize) -> std::io::Result<String> {
            Ok(self.0.clone())
        }
        fn stream(&mut self, _: i64) -> std::io::Result<Box<dyn BufRead>> {
            unreachable!()
        }
    }
    let mut shorter = Page(page(lab.tx() - 1));
    lab.refuses(
        &target,
        &backup,
        &good,
        &mut shorter,
        "the source is only at",
    );
    // An answer that names no source.
    for body in ["{}", "", "[]"] {
        let mut silent = Page(body.into());
        lab.refuses(
            &target,
            &backup,
            &good,
            &mut silent,
            "does not state its store id",
        );
    }
    // The source no longer serves the feed from a cursor this old.
    let mut boundary = Fixed(|| {
        Err(std::io::Error::other(SourceRefused(
            "HTTP 409: restart at 90".into(),
        )))
    });
    lab.refuses(
        &target,
        &backup,
        &good,
        &mut boundary,
        "HTTP 409: restart at 90",
    );
    // Not reachable: no refusal, and nothing built either.
    let mut down = Fixed(|| Err(std::io::Error::other("connection refused")));
    let receipt = lab.receipt(&good);
    let error = start(&target, &backup, &receipt, &mut down).unwrap_err();
    assert!(matches!(error, StartError::Source(_)), "{error:?}");
    assert!(!Path::new(&target).exists() && interrupted(&target).is_none());
    // Its history was removed or restored since: a new epoch.
    lab.live.0.borrow().mint_log_epoch("test").unwrap();
    let mut live = lab.live.clone();
    lab.refuses(&target, &backup, &good, &mut live, "Take a new backup");
}

#[test]
fn a_backup_file_that_is_not_a_whole_source_store_is_refused() {
    let target = |lab: &Lab| lab.path("follower.db");
    for (sql, why) in [
        ("CREATE TABLE replica_progress(id)", "is of a follower"),
        ("DELETE FROM store_identity", "not a readable store"),
        ("DROP TABLE log_epoch", "not a readable store"),
        ("DELETE FROM log_epoch", "not a readable store"),
        (
            "PRAGMA foreign_keys=OFF; DELETE FROM transactions",
            "transaction log is empty",
        ),
        (
            "PRAGMA foreign_keys=OFF; DELETE FROM transactions WHERE id > 5",
            "ends before its facts",
        ),
        (
            "PRAGMA foreign_keys=OFF; DELETE FROM transactions WHERE id = 2",
            "refers to rows it does not carry",
        ),
        (
            "ALTER TABLE facts ADD COLUMN newer TEXT",
            "wrote the backup",
        ),
        (
            "ALTER TABLE graphs DROP COLUMN labels_valid_to",
            "wrote the backup",
        ),
        (
            "UPDATE store_identity SET store_id = 'urn:uuid:else'",
            "the receipt states store",
        ),
    ] {
        let lab = Lab::new();
        let (backup, receipt) = lab.altered(sql);
        lab.refuses(&target(&lab), &backup, &receipt, &mut lab.live.clone(), why);
    }

    let lab = Lab::new();
    let (backup, good) = lab.backup();
    let live = || lab.live.clone();
    // One changed byte, then a truncated file.
    let bytes = fs::read(&backup).unwrap();
    let mut flipped = bytes.clone();
    *flipped.last_mut().unwrap() ^= 1;
    fs::write(&backup, &flipped).unwrap();
    lab.refuses(&target(&lab), &backup, &good, &mut live(), "SHA-256");
    for damaged in [&bytes[..bytes.len() / 2], b"not a database".as_slice()] {
        fs::write(&backup, damaged).unwrap();
        lab.refuses(&target(&lab), &backup, &good, &mut live(), "SHA-256");
        // Even a receipt that vouches for the damaged bytes does not help.
        let mut vouched = good.clone();
        vouched["sha256"] = json!(file_sha256(Path::new(&backup)).unwrap());
        lab.refuses(&target(&lab), &backup, &vouched, &mut live(), "the backup");
    }
    fs::write(&backup, &bytes).unwrap();
    // Committed pages beside the file, outside its hash.
    let wal = format!("{backup}-wal");
    fs::write(&wal, b"pages").unwrap();
    lab.refuses(
        &target(&lab),
        &backup,
        &good,
        &mut live(),
        "take the backup as one file",
    );
    fs::remove_file(&wal).unwrap();
    let folder = lab.dir.path().to_str().unwrap();
    lab.refuses(
        &target(&lab),
        folder,
        &good,
        &mut live(),
        "not a regular file",
    );
    lab.refuses(
        &target(&lab),
        &lab.path("no.db"),
        &good,
        &mut live(),
        "cannot read",
    );
}

#[test]
fn an_existing_target_is_refused_and_unchanged() {
    let lab = Lab::new();
    let following = lab.path("following.db");
    lab.start(&following).unwrap();
    fs::remove_file(lab.path("backup.db")).unwrap();
    let (backup, good) = lab.backup();
    let live = || lab.live.clone();
    // Opened once first, so that reading it creates no new log file.
    drop(Store::open(&following).unwrap());
    lab.refuses(&following, &backup, &good, &mut live(), "already follows");

    let plain = lab.path("plain.db");
    drop(Store::open(&plain).unwrap());
    let empty = lab.path("empty.db");
    fs::write(&empty, b"").unwrap();
    for target in [&plain, &empty] {
        lab.refuses(target, &backup, &good, &mut live(), "needs a new path");
    }
    for suffix in ["-wal", "-journal", ".ownership.json"] {
        let target = lab.path("side.db");
        let sidecar = format!("{target}{suffix}");
        fs::write(&sidecar, b"theirs").unwrap();
        lab.refuses(
            &target,
            &backup,
            &good,
            &mut live(),
            "belongs to an earlier store",
        );
        fs::remove_file(sidecar).unwrap();
    }
}

#[test]
fn an_ambiguous_retraction_after_the_start_stops_the_follower_with_its_reason() {
    let lab = Lab::new();
    let target = lab.path("follower.db");
    lab.start(&target).unwrap();
    let mut replica = Store::open(&target).unwrap();
    let source = lab.live.0.clone();
    let good = write(
        &mut source.borrow_mut(),
        "ROOT",
        "urn:e:7",
        "ok",
        Op::Assert,
        "2024-03-01",
    );
    let bad = write(
        &mut source.borrow_mut(),
        "ROOT",
        "urn:e:4",
        "last",
        Op::Retract,
        "2024-03-02",
    );
    forget_close(&source.borrow(), bad);
    let stopped = |halt: Halt| {
        let want = format!("retraction in tx {bad} has no unambiguous valid-time close");
        assert!(
            matches!(&halt, Halt::Refused(r) if r.contains(&want)),
            "{halt:?}"
        );
    };
    let mut follower = Follower::open(&mut replica, lab.live.clone()).unwrap();
    // The tail applies what precedes it, then stops instead of reconnecting.
    stopped(follower.tail_once(None).unwrap_err());
    assert_eq!(follower.cursor(), good);
    // A restart pages from the cursor and stops at the same place.
    stopped(follower.bootstrap(PACE, &mut |_| {}).unwrap_err());
    assert_eq!(follower.cursor(), good);
    drop(follower);
    assert!(live_digest(&replica).iter().any(|f| f.contains("urn:e:4 ")));

    // A backup that ends right before it does not start either.
    let late = Lab::new();
    let (backup, receipt) = late.backup();
    let bad = write(
        &mut late.live.0.borrow_mut(),
        "ROOT",
        "urn:e:4",
        "last",
        Op::Retract,
        "2024-03-02",
    );
    forget_close(&late.live.0.borrow(), bad);
    let why = format!("tx {bad} has no unambiguous");
    let target = late.path("follower.db");
    late.refuses(&target, &backup, &receipt, &mut late.live.clone(), &why);
}

/// Not a test of its own: the process that is killed in the test below.
#[test]
#[ignore = "run by a_killed_start_leaves_no_follower_and_the_next_one_sees_it"]
fn killed_child() {
    let Ok(plan) = std::env::var("QUIPU_TEST_KILLED_START") else {
        return;
    };
    let plan: Json = serde_json::from_str(&plan).unwrap();
    let field = |name: &str| plan[name].as_str().unwrap().to_owned();
    struct Page(String);
    impl Feed for Page {
        fn page(&mut self, _: i64, _: usize) -> std::io::Result<String> {
            Ok(self.0.clone())
        }
        fn stream(&mut self, _: i64) -> std::io::Result<Box<dyn BufRead>> {
            unreachable!()
        }
    }
    let at = if field("stage") == "copying" {
        Stage::Copying
    } else {
        Stage::Built
    };
    let _ = start_observed(
        &field("target"),
        &field("backup"),
        &field("receipt"),
        &mut Page(field("page")),
        // No destructor runs, as with SIGKILL.
        &mut |stage| {
            if stage == at {
                std::process::abort();
            }
        },
    );
}

#[test]
fn a_killed_start_leaves_no_follower_and_the_next_one_sees_it() {
    for stage in ["copying", "built"] {
        let lab = Lab::new();
        let target = lab.path("follower.db");
        let (backup, good) = lab.backup();
        let plan = json!({
            "stage": stage, "target": target, "backup": backup,
            "receipt": lab.receipt(&good),
            "page": lab.live.page_json(lab.tx(), 1).unwrap(),
        });
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "follow_start::tests::killed_child", "--ignored"])
            .env("QUIPU_TEST_KILLED_START", plan.to_string())
            .output()
            .unwrap();
        assert!(
            !output.status.success(),
            "{stage}: the child was not killed"
        );
        let left = interrupted(&target).unwrap_or_else(|| panic!("{stage}: {output:?}"));
        assert!(left.join("follower.db").exists(), "{stage}");
        // No target: nothing can be served or followed there.
        assert!(!Path::new(&target).exists(), "{stage}");
        assert!(Store::open_read_only(&target).is_err(), "{stage}");
        lab.refuses(
            &target,
            &backup,
            &good,
            &mut lab.live.clone(),
            "was interrupted",
        );
        // Once the operator has removed it, the same start completes.
        fs::remove_dir_all(&left).unwrap();
        lab.start_again(&target, &backup, &good);
        assert!(interrupted(&target).is_none());
        assert!(!left.exists());
    }
}

impl Lab {
    fn start_again(&self, target: &str, backup: &str, receipt: &Json) {
        let receipt = self.receipt(receipt);
        start(target, backup, &receipt, &mut self.live.clone()).unwrap();
        let replica = Store::open(target).unwrap();
        assert_eq!(live_digest(&replica), live_digest(&self.live.0.borrow()));
    }
}

#[test]
fn a_target_that_appears_during_the_start_is_not_replaced() {
    let lab = Lab::new();
    let target = lab.path("follower.db");
    let (backup, good) = lab.backup();
    let receipt = lab.receipt(&good);
    let error = start_observed(
        &target,
        &backup,
        &receipt,
        &mut lab.live.clone(),
        &mut |s| {
            if s == Stage::Built {
                fs::write(&target, b"theirs").unwrap();
            }
        },
    )
    .unwrap_err();
    assert!(matches!(error, StartError::Store(_)), "{error:?}");
    assert_eq!(fs::read(&target).unwrap(), b"theirs");
    fs::remove_file(&target).unwrap();
    // A backup rewritten while it is read is refused and leaves nothing.
    let error = start_observed(
        &target,
        &backup,
        &receipt,
        &mut lab.live.clone(),
        &mut |s| {
            if s == Stage::Copying {
                let bytes = fs::read(&backup).unwrap();
                fs::write(&backup, bytes).unwrap();
            }
        },
    )
    .unwrap_err();
    assert!(
        matches!(&error, StartError::Refused(r) if r.contains("changed while")),
        "{error:?}"
    );
    assert!(!Path::new(&target).exists() && interrupted(&target).is_none());
    // Of two starts at once, the second is refused and the first completes.
    let mut second = None;
    start_observed(
        &target,
        &backup,
        &receipt,
        &mut lab.live.clone(),
        &mut |s| {
            if s == Stage::Built {
                let staging = Staging::create(Path::new(&target));
                second = Some(matches!(staging, Err(StartError::Refused(_))));
            }
        },
    )
    .unwrap();
    assert_eq!(second, Some(true));
}

/// The rows of a table, or `None` when the store has no such table.
fn rows(store: &Store, table: &str) -> Option<i64> {
    store
        .conn
        .query_row(&format!("SELECT COUNT(*) FROM \"{table}\""), [], |r| {
            r.get(0)
        })
        .ok()
}

#[test]
fn no_authority_comes_from_the_backup_and_only_the_applier_writes() {
    // An enforced owner on disk, with a grant and a signing enrolment.
    let home = tempfile::tempdir().unwrap();
    let owner = home.path().join("owner.db");
    let owner = owner.to_str().unwrap();
    drop(Store::open(owner).unwrap());
    Store::adopt(owner).unwrap();
    let lab = Lab::over(Store::open(owner).unwrap());
    {
        let mut source = lab.live.0.borrow_mut();
        source.require_ownership().unwrap();
        source
            .conn
            .execute_batch(
                "INSERT INTO writer_grants VALUES ('grant', 1, 'secret');
                 CREATE TABLE IF NOT EXISTS local_secret(key TEXT);
                 INSERT INTO local_secret VALUES ('secret');",
            )
            .unwrap();
        source
            .load_shapes("rules", "<urn:a> <urn:p> <urn:b> .", "2024-01-07")
            .unwrap();
    }
    let target = lab.path("follower.db");
    lab.start(&target).unwrap();
    let mut replica = Store::open(&target).unwrap();
    let source = lab.live.0.borrow();
    assert_ne!(replica.store_id().unwrap(), source.store_id().unwrap());
    assert_ne!(replica.log_epoch().unwrap(), source.log_epoch().unwrap());
    // Every table either is carried, or holds what a new follower's holds.
    let fresh = Store::open_in_memory().unwrap();
    crate::applier::Applier::open(&fresh).unwrap();
    let tables: Vec<String> = replica
        .conn
        .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    // Local pins and derived rows that every writable open builds from the
    // carried history, and the start's own cursor.
    let built = [
        "writer_graph_instances",
        "search_graph_members",
        "replica_progress",
        "replica_tx_map",
        "replica_backup_start",
    ];
    for table in &tables {
        if CARRIED.contains(&table.as_str()) || built.contains(&table.as_str()) {
            continue;
        }
        assert_eq!(rows(&replica, table), rows(&fresh, table), "{table}");
    }
    for table in ["local_secret", "ownership_enforcement"] {
        assert!(rows(&source, table).is_some() && rows(&replica, table).is_none());
    }
    assert!(rows(&source, "shapes") > Some(0) && rows(&replica, "shapes") == Some(0));
    assert!(replica.require_ownership().is_err());
    drop(source);

    // No write but the applier's: on this handle, a new one, or a copy.
    let copy = lab.path("copy.db");
    Connection::open(&target)
        .unwrap()
        .execute("VACUUM INTO ?1", [&copy])
        .unwrap();
    let before = live_digest(&replica);
    for mut store in [Store::open(&target).unwrap(), Store::open(&copy).unwrap()] {
        let datum = Datum {
            entity: store.lookup("urn:e:1").unwrap().unwrap(),
            attribute: store.lookup("urn:p:title").unwrap().unwrap(),
            value: Value::Str("second writer".into()),
            valid_from: "2024-04-01".into(),
            valid_to: None,
            op: Op::Assert,
        };
        // The gated writer names the reason.
        let error = store.transact(&[datum], "2024-04-01", None, None);
        let error = error.unwrap_err().to_string();
        assert!(error.contains("read-only replica"), "{error}");
        // SQLite refuses the rest, down to a bare statement.
        assert!(store.graph_create("urn:g:mine").is_err());
        assert!(store.intern("urn:mine").is_err());
        let shapes = "<urn:a> <urn:p> <urn:b> .";
        assert!(store.load_shapes("mine", shapes, "2024-04-01").is_err());
        assert!(store.mint_log_epoch("mine").is_err());
        let bare = store.conn.execute("DELETE FROM facts", []).unwrap_err();
        assert!(bare.to_string().contains("readonly"), "{bare}");
        assert_eq!(live_digest(&store), before);
        // Its own keyword index is derived, so building it is allowed.
        store.initialize_lexical_index().unwrap();
        while !store.backfill_lexical_batch(2).unwrap().complete {}
        assert!(store.intern("urn:mine").is_err());
    }
    // Nor can it be made an owner afterwards.
    let adopted = Store::adopt(&copy).unwrap_err();
    assert!(
        adopted.to_string().contains("read-only replica"),
        "{adopted}"
    );
    write(
        &mut lab.live.0.borrow_mut(),
        "urn:g:b",
        "urn:e:8",
        "fed",
        Op::Assert,
        "2024-04-02",
    );
    let mut follower = Follower::open(&mut replica, lab.live.clone()).unwrap();
    follower.bootstrap(PACE, &mut |_| {}).unwrap();
    drop(follower);
    assert_eq!(live_digest(&replica), live_digest(&lab.live.0.borrow()));
    // The applier's admission ends with each frame.
    assert!(replica.graph_create("urn:g:mine").is_err());
}

#[test]
fn carried_tables_are_replicated_content_in_both_catalogues() {
    use crate::share_completeness::{Disposition, disposition};
    let store = Store::open_in_memory().unwrap();
    let data = crate::store_replica::catalog::inspect(&store).unwrap();
    for table in CARRIED {
        assert_eq!(disposition(table), Some(Disposition::Content), "{table}");
        assert!(data.iter().any(|t| t.name == *table), "{table}");
    }
}

#[test]
fn a_term_space_is_kept_and_a_graph_in_another_file_is_named_not_implied() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("spaced.db");
    let lab = Lab::over(Store::create_in_space(path.to_str().unwrap(), 3).unwrap());
    write(
        &mut lab.live.0.borrow_mut(),
        "urn:g:cold",
        "urn:e:9",
        "cold",
        Op::Assert,
        "2024-05-01",
    );
    lab.live
        .0
        .borrow()
        .conn
        .execute_batch(
            "UPDATE graphs SET lifecycle = 'frozen' WHERE g = \
             (SELECT id FROM terms WHERE iri = 'urn:g:cold')",
        )
        .unwrap();
    let target = lab.path("follower.db");
    let started = lab.start(&target).unwrap();
    assert_eq!(started.graphs_elsewhere, ["urn:g:cold"]);
    let replica = Store::open(&target).unwrap();
    assert!(!graphs(&replica).iter().any(|(iri, _)| iri == "urn:g:cold"));
    let source = lab.live.0.borrow();
    for iri in ["urn:e:1", "urn:e:4", "urn:g:a"] {
        assert_eq!(replica.lookup(iri).unwrap(), source.lookup(iri).unwrap());
    }
    drop(source);
    // The feed's new terms are allocated in the same space.
    write(
        &mut lab.live.0.borrow_mut(),
        "ROOT",
        "urn:e:new",
        "new",
        Op::Assert,
        "2024-05-02",
    );
    let mut replica = replica;
    let mut follower = Follower::open(&mut replica, lab.live.clone()).unwrap();
    follower.bootstrap(PACE, &mut |_| {}).unwrap();
    drop(follower);
    let of = |s: &Store| s.lookup("urn:e:new").unwrap().unwrap();
    assert_eq!(of(&replica), of(&lab.live.0.borrow()));
}

#[path = "follow_start_guard_tests.rs"]
mod guard;
