//! Disposable native files. Keep the same writer and binding through retirement.
use super::*;

#[test]
fn ownership_local_transfer_seals_the_cut_and_fences_retained_writers() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("source.db");
    let b = dir.path().join("destination.db");
    let c = dir.path().join("other.db");
    let source = a.to_str().unwrap();
    let dest = b.to_str().unwrap();
    drop(Store::open(source).unwrap());
    let epoch = Store::adopt(source).unwrap();
    let mut held = Store::open(source).unwrap();
    let binding = a.with_extension("db.ownership.json");
    let before = std::fs::read(&binding).unwrap();
    let mut other = Store::open(c.to_str().unwrap()).unwrap();
    write(&mut held, 1).unwrap();
    let id = held.store_id().unwrap();
    assert!(Store::transfer_local(source, dest, &id, "stale").is_err());
    assert!(Store::transfer_local(source, dest, "wrong", &epoch).is_err());
    assert!(!b.exists());
    write(&mut held, 2).unwrap();
    let cut = transactions(&held);
    let next = Store::transfer_local(source, dest, &id, &epoch).unwrap();
    assert_ne!(next, epoch);
    assert_eq!(std::fs::read(binding).unwrap(), before);
    let mut successor = Store::open(dest).unwrap();
    successor.require_ownership().unwrap();
    assert_eq!(successor.store_id().unwrap(), id);
    assert_eq!(transactions(&successor), cut);
    write(&mut successor, 3).unwrap();
    write(&mut other, 4).unwrap();
    assert!(write(&mut held, 5).is_err());
    assert!(held.conn.execute("DELETE FROM transactions", []).is_err());
    assert_eq!(transactions(&held), cut);
    assert_eq!(transactions(&successor), cut + 1);
    assert!(Store::adopt(source).is_err());
    assert!(Store::transfer_local(source, dest, &id, &epoch).is_err());
    let replay = dir.path().join("replay.db");
    assert!(Store::transfer_local(source, replay.to_str().unwrap(), &id, &epoch).is_err());
    assert!(!replay.exists());
    drop(held);
    drop(successor);
    let mut reopened = Store::open(source).unwrap();
    assert!(write(&mut reopened, 6).is_err());
    assert_eq!(transactions(&reopened), cut);
    assert_eq!(Store::open(dest).unwrap().log_epoch().unwrap(), next);
}

#[test]
fn ownership_transfer_refuses_while_an_earlier_commit_holds_the_writer_lock() {
    use std::sync::mpsc;
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("source.db");
    let b = dir.path().join("destination.db");
    let source = a.to_str().unwrap();
    let dest = b.to_str().unwrap();
    drop(Store::open(source).unwrap());
    let epoch = Store::adopt(source).unwrap();
    let held = Store::open(source).unwrap();
    let id = held.store_id().unwrap();
    held.conn.execute_batch("CREATE TABLE probe(x)").unwrap();
    let fence = held.ownership_fence.clone().unwrap();
    let (arrived, arrival) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    *fence.before_commit.lock().unwrap() = Some(Box::new(move || {
        arrived.send(()).unwrap();
        resume.recv_timeout(Duration::from_secs(10)).unwrap();
    }));
    let worker = std::thread::spawn(move || {
        held.conn
            .execute("INSERT INTO probe VALUES(1)", [])
            .unwrap();
        held
    });
    arrival.recv_timeout(Duration::from_secs(10)).unwrap();
    let blocked = Store::transfer_local(source, dest, &id, &epoch);
    release.send(()).unwrap();
    let held = worker.join().unwrap();
    *fence.before_commit.lock().unwrap() = None;
    assert!(blocked.is_err());
    assert!(!b.exists());
    Store::transfer_local(source, dest, &id, &epoch).unwrap();
    assert!(
        held.conn
            .execute("INSERT INTO probe VALUES(2)", [])
            .is_err()
    );
    let successor = Store::open(dest).unwrap();
    assert_eq!(count(&successor, "probe"), 1);
    assert_eq!(count(&held, "probe"), 1);
}

#[test]
fn ownership_transfer_crash_after_barrier_leaves_both_paths_closed() {
    const CHILD: &str = "QUIPU_TEST_TRANSFER_CHILD_DIR";
    if let Some(path) = std::env::var_os(CHILD) {
        let dir = std::path::PathBuf::from(path);
        let a = dir.join("a.db");
        let b = dir.join("b.db");
        let source = a.to_str().unwrap();
        let held = Store::open(source).unwrap();
        super::super::ownership::transfer::relocate(
            source,
            b.to_str().unwrap(),
            &held.store_id().unwrap(),
            &held.log_epoch().unwrap(),
            || std::process::exit(73),
        )
        .unwrap();
        panic!("did not interrupt transfer");
    }
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.db");
    let b = dir.path().join("b.db");
    let source = a.to_str().unwrap();
    let dest = b.to_str().unwrap();
    drop(Store::open(source).unwrap());
    Store::adopt(source).unwrap();
    let mut held = Store::open(source).unwrap();
    write(&mut held, 1).unwrap();
    let old = dir.path().join("before.db");
    held.conn
        .execute("VACUUM INTO ?1", [old.to_str().unwrap()])
        .unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            &format!(
                "{}::ownership_transfer_crash_after_barrier_leaves_both_paths_closed",
                module_path!().split_once("::").unwrap().1
            ),
        ])
        .env(CHILD, dir.path())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(73));
    assert!(write(&mut held, 2).is_err());
    drop(held);
    for path in [source, dest] {
        assert!(Store::open(path).unwrap().require_ownership().is_err());
        assert!(Store::adopt(path).is_err());
    }
    // A DB-only rollback cannot reopen the retired path even with its
    // unchanged, previously valid ownership binding.
    std::fs::rename(old, &a).unwrap();
    assert!(Store::open(source).unwrap().require_ownership().is_err());
    assert!(Store::adopt(source).is_err());
}
