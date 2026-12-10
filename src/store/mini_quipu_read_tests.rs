//! Read-only admission must preserve every byte and directory entry.
use super::*;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

fn snapshot(dir: &Path) -> BTreeMap<std::ffi::OsString, Vec<u8>> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|f| {
            let f = f.unwrap();
            (
                f.file_name(),
                Sha256::digest(std::fs::read(f.path()).unwrap()).to_vec(),
            )
        })
        .collect()
}

#[test]
fn missing_and_nonregular_paths_create_nothing() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (_home, mq, _) = pinned_legacy(dir.path());
    let entry = mq.entry().clone();
    drop(mq);
    let before = snapshot(dir.path());
    assert!(MiniQuipu::open_read_only(&dir.path().join("missing.db"), &entry).is_err());
    assert!(MiniQuipu::open_read_only(dir.path(), &entry).is_err());
    assert_eq!(snapshot(dir.path()), before);
}

#[test]
fn reads_and_write_refusals_preserve_files_and_sidecars() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (_home, mq, path) = pinned_legacy(dir.path());
    let entry = mq.entry().clone();
    let head = mq.head().unwrap();
    let d = datum(mq.store(), "urn:item", Value::Str("forbidden".into()));
    drop(mq);
    // Existing irrelevant sidecars must remain byte-identical too.
    std::fs::write(dir.path().join("mini.db-journal"), b"retained").unwrap();
    let before = snapshot(dir.path());
    let mut reader = MiniQuipu::open_read_only(&path, &entry).unwrap();
    assert_eq!(reader.entry(), &entry);
    assert_eq!(reader.head().unwrap(), head);
    assert_eq!(reader.at(&head).unwrap().tx, Some(head.tx));
    assert!(
        super::super::super::retire::fenced(reader.store())
            .unwrap()
            .is_none()
    );
    assert!(reader.transact(LEG, &[d], LATER, None).is_err());
    assert!(
        reader
            .store()
            .conn
            .execute("DELETE FROM facts", [])
            .is_err()
    );
    drop(reader);
    assert_eq!(snapshot(dir.path()), before);
}

#[test]
fn foreign_identity_epoch_and_registry_refuse() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (_home, mq, path) = pinned_legacy(dir.path());
    let entry = mq.entry().clone();
    drop(mq);
    let before = snapshot(dir.path());
    for field in 0..3 {
        let mut wrong = entry.clone();
        match field {
            0 => wrong.store_id.push_str("-wrong"),
            1 => wrong.log_epoch.push_str("-wrong"),
            _ => wrong.name.push_str("-wrong"),
        }
        assert!(MiniQuipu::open_read_only(&path, &wrong).is_err());
    }
    assert_eq!(snapshot(dir.path()), before);
}

#[cfg(unix)]
#[test]
fn symlinks_refuse_without_changes() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (_home, mq, path) = pinned_legacy(dir.path());
    let entry = mq.entry().clone();
    drop(mq);
    let link = dir.path().join("link.db");
    std::os::unix::fs::symlink(&path, &link).unwrap();
    let before = snapshot(dir.path());
    assert!(MiniQuipu::open_read_only(&link, &entry).is_err());
    assert_eq!(snapshot(dir.path()), before);
}

#[cfg(unix)]
#[test]
fn replacement_symlink_between_admission_and_open_refuses() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (_home, mq, path) = pinned_legacy(dir.path());
    drop(mq);
    let target = dir.path().join("target.db");
    let before = std::fs::read(&path).unwrap();
    let mut admitted = None;
    let result = super::super::read::open_strict(&path, || {
        std::fs::rename(&path, &target).unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        admitted = Some(snapshot(dir.path()));
    });
    assert!(
        result.is_err(),
        "SQLite must refuse the replacement symlink"
    );
    assert_eq!(std::fs::read(target).unwrap(), before);
    assert_eq!(snapshot(dir.path()), admitted.unwrap());
}

#[test]
fn wal_appearing_between_admission_and_open_refuses_without_sidecars() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (_home, mq, path) = pinned_legacy(dir.path());
    drop(mq);
    let before = std::fs::read(&path).unwrap();
    let mut wal = path.as_os_str().to_owned();
    wal.push("-wal");
    let mut admitted = None;
    let result = super::super::read::open_strict(&path, || {
        std::fs::write(&wal, b"uncheckpointed WAL").unwrap();
        admitted = Some(snapshot(dir.path()));
    });
    assert!(result.err().unwrap().to_string().contains("WAL"));
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(std::fs::read(&wal).unwrap(), b"uncheckpointed WAL");
    assert_eq!(snapshot(dir.path()), admitted.unwrap());
}

#[test]
fn old_schema_and_live_wal_refuse_without_changes() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (_home, mq, path) = pinned_legacy(dir.path());
    let entry = mq.entry().clone();
    let before = snapshot(dir.path());
    let err = MiniQuipu::open_read_only(&path, &entry)
        .err()
        .unwrap()
        .to_string();
    assert!(err.contains("WAL"), "{err}");
    assert_eq!(snapshot(dir.path()), before);
    mq.store()
        .conn
        .execute_batch("ALTER TABLE facts RENAME COLUMN retracted_tx TO old_retracted_tx")
        .unwrap();
    drop(mq);
    let before = snapshot(dir.path());
    let err = MiniQuipu::open_read_only(&path, &entry)
        .err()
        .unwrap()
        .to_string();
    assert!(err.contains("schema"), "{err}");
    assert_eq!(snapshot(dir.path()), before);
}
