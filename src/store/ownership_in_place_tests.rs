use super::*;
use std::process::Command;

fn snapshot() -> (tempfile::TempDir, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let owner = dir.path().join("owner.db").to_str().unwrap().to_owned();
    let copy = dir.path().join("snapshot.db").to_str().unwrap().to_owned();
    drop(Store::open(&owner).unwrap());
    Store::adopt(&owner).unwrap();
    fs::copy(&owner, &copy).unwrap();
    (dir, owner, copy)
}

#[test]
fn refuses_current_owner_and_existing_records() {
    let (_dir, owner, copy) = snapshot();
    fs::copy(sidecar(Path::new(&owner)), sidecar(Path::new(&copy))).unwrap();
    for path in [owner, copy] {
        let before = fs::read(&path).unwrap();
        let record = sidecar(Path::new(&path));
        let binding = fs::read(&record).unwrap();
        let err = Store::restore_independent_in_place(&path).unwrap_err();
        assert!(err.to_string().contains("ownership record exists"), "{err}");
        assert_eq!(before, fs::read(path).unwrap());
        assert_eq!(binding, fs::read(record).unwrap());
    }
}

#[test]
fn refuses_enrollment_retirement_and_incomplete_snapshots() {
    for (sql, why) in [
        (
            "CREATE TABLE ownership_handoff_enrollment(payload TEXT)",
            "enrolled startup",
        ),
        (
            "UPDATE ownership_enforcement SET phase='pending'",
            "incomplete",
        ),
        (
            "DROP TABLE ownership_enforcement",
            "requires an enforced snapshot",
        ),
        ("DELETE FROM ownership_enforcement", "incomplete"),
        ("DELETE FROM log_epoch", "incomplete"),
        ("DELETE FROM store_identity", "incomplete"),
        ("", "already reserved"),
    ] {
        let (_dir, _, path) = snapshot();
        if sql.is_empty() {
            fs::write(format!("{path}.ownership.retired"), b"").unwrap();
        } else {
            Connection::open(&path).unwrap().execute_batch(sql).unwrap();
        }
        let before = fs::read(&path).unwrap();
        let err = Store::restore_independent_in_place(&path).unwrap_err();
        assert!(err.to_string().contains(why), "{err}");
        assert_eq!(before, fs::read(&path).unwrap());
        assert!(!sidecar(Path::new(&path)).exists());
    }
}

#[test]
fn exit_at_in_place_commit_boundary() {
    let Ok(path) = std::env::var("QUIPU_TEST_RECOVERY_CHILD") else {
        return;
    };
    let after = std::env::var("QUIPU_TEST_RECOVERY_AFTER").unwrap() == "true";
    recover(Path::new(&path), |committed| {
        if after == committed {
            // No SQLite close, destructors or rollback.
            std::process::exit(73);
        }
    })
    .unwrap();
    panic!("missed crash point");
}

fn crash(after: bool) {
    let (_dir, _, path) = snapshot();
    let original = Store::open_read_only(&path).unwrap();
    let id = original.store_id().unwrap();
    let old = original.log_epoch().unwrap();
    drop(original);
    let status = Command::new(std::env::current_exe().unwrap())
        .arg("exit_at_in_place_commit_boundary")
        .env("QUIPU_TEST_RECOVERY_CHILD", &path)
        .env("QUIPU_TEST_RECOVERY_AFTER", after.to_string())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(73));
    let store = Store::open(&path).unwrap();
    assert_eq!(store.store_id().unwrap(), id);
    assert_eq!(store.log_epoch().unwrap() != old, after);
    assert_eq!(store.require_ownership().is_ok(), after);
    assert_eq!(
        store
            .conn
            .execute("INSERT INTO terms(iri) VALUES('urn:probe')", [])
            .is_ok(),
        after
    );
}

#[test]
fn crash_before_commit_remains_unbound() {
    crash(false);
}

#[test]
fn crash_after_commit_is_writable() {
    crash(true);
}

#[test]
fn idle_reader_blocks_recovery_until_closed() {
    let (_dir, _, path) = snapshot();
    let reader = Store::open_read_only(&path).unwrap();
    let old = reader.log_epoch().unwrap();
    let id = reader.store_id().unwrap();
    let inode = fs::metadata(&path).unwrap().ino();
    let err = Store::restore_independent_in_place(&path).unwrap_err();
    assert!(err.to_string().contains("snapshot is open"), "{err}");
    assert_eq!(reader.log_epoch().unwrap(), old);
    drop(reader);
    let epoch = Store::restore_independent_in_place(&path).unwrap();
    assert_ne!(epoch, old);
    assert_eq!(fs::metadata(&path).unwrap().ino(), inode);
    let recovered = Store::open(&path).unwrap();
    recovered.require_ownership().unwrap();
    assert_eq!(recovered.log_epoch().unwrap(), epoch);
    assert_eq!(recovered.store_id().unwrap(), id);
}
