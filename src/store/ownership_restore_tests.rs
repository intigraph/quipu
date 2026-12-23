//! Disposable native files. A refusal must leave the directory untouched.
use super::Store;
use std::path::Path;

struct Lab(tempfile::TempDir);

impl Lab {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }
    fn path(&self, name: &str) -> String {
        self.0.path().join(name).to_str().unwrap().to_owned()
    }
    fn enforced(&self, name: &str) -> (String, Store) {
        let path = self.path(name);
        drop(Store::open(&path).unwrap());
        Store::adopt(&path).unwrap();
        let store = Store::open(&path).unwrap();
        (path, store)
    }
    fn files(&self) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(self.0.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            // SQLite may create or drop these for any reader.
            .filter(|n| !n.ends_with("-wal") && !n.ends_with("-shm"))
            .collect();
        names.sort();
        names
    }
    /// The restore refuses with `why` and creates nothing.
    fn refuses(&self, restore: fn(&str, &str) -> crate::Result<String>, source: &str, why: &str) {
        let before = self.files();
        let target = self.path("refused.db");
        let error = restore(source, &target).unwrap_err().to_string();
        assert!(error.contains(why), "{error}");
        assert_eq!(self.files(), before, "a refusal leaves no partial output");
    }
}

fn write(store: &Store, tag: &str) -> rusqlite::Result<usize> {
    store
        .conn
        .execute("INSERT INTO terms(iri) VALUES(?1)", [tag])
}

#[test]
fn an_active_enforced_source_needs_the_explicit_choice() {
    let lab = Lab::new();
    let (source, held) = lab.enforced("source.db");
    let epoch = held.log_epoch().unwrap();
    lab.refuses(Store::restore, &source, "--independent-recovery");
    assert_eq!(held.log_epoch().unwrap(), epoch);

    let target = lab.path("recovered.db");
    let minted = Store::restore_independent(&source, &target).unwrap();
    assert_ne!(minted, epoch);
    let recovered = Store::open(&target).unwrap();
    recovered.require_ownership().unwrap();
    assert_eq!(recovered.store_id().unwrap(), held.store_id().unwrap());
    // The accepted risk, pinned: neither writer is stopped.
    write(&held, "urn:source").unwrap();
    write(&recovered, "urn:recovered").unwrap();
    // The choice does not permit overwriting an existing destination.
    let bytes = std::fs::read(&target).unwrap();
    assert!(Store::restore_independent(&source, &target).is_err());
    assert_eq!(std::fs::read(&target).unwrap(), bytes);
}

#[test]
fn a_snapshot_taken_before_retirement_needs_the_explicit_choice() {
    let lab = Lab::new();
    let (source, held) = lab.enforced("source.db");
    let snapshot = lab.path("before.db");
    held.conn.execute("VACUUM INTO ?1", [&snapshot]).unwrap();
    let (id, epoch) = (held.store_id().unwrap(), held.log_epoch().unwrap());
    let owner = lab.path("owner.db");
    Store::transfer_local(&source, &owner, &id, &epoch).unwrap();

    lab.refuses(Store::restore, &snapshot, "--independent-recovery");
    let target = lab.path("recovered.db");
    Store::restore_independent(&snapshot, &target).unwrap();
    assert_eq!(Store::open(&target).unwrap().store_id().unwrap(), id);
    write(&Store::open(&owner).unwrap(), "urn:owner").unwrap();
}

#[test]
fn a_retired_or_incomplete_source_refuses_even_with_the_choice() {
    let lab = Lab::new();
    let (source, held) = lab.enforced("source.db");
    let (id, epoch) = (held.store_id().unwrap(), held.log_epoch().unwrap());
    Store::transfer_local(&source, &lab.path("owner.db"), &id, &epoch).unwrap();
    // A transfer interrupted before its database barrier: record only.
    let (torn, _torn) = lab.enforced("torn.db");
    std::fs::write(lab.path("torn.db.ownership.retired"), b"").unwrap();
    // The barrier travels with a renamed copy, which has no record beside it.
    let copy = lab.path("retired-copy.db");
    held.conn.execute("VACUUM INTO ?1", [&copy]).unwrap();
    let link = lab.path("link.db");
    std::os::unix::fs::symlink(Path::new(&torn), &link).unwrap();

    for restore in [Store::restore, Store::restore_independent] {
        lab.refuses(restore, &source, "already reserved");
        lab.refuses(restore, &torn, "already reserved");
        lab.refuses(restore, &link, "already reserved");
        lab.refuses(restore, &copy, "incomplete, retired or malformed");
    }
}

/// Change the source after the first check passes. The copy carries the new
/// state, and its refusal must leave neither a destination nor staging behind.
fn refuses_after(independent: bool, why: &str, setup: fn(&Lab) -> String, change: fn(&Lab, &str)) {
    let lab = Lab::new();
    let source = setup(&lab);
    let target = lab.path("target.db");
    let mut before = Vec::new();
    let error = super::restore(
        &source,
        &target,
        independent,
        || {
            change(&lab, &source);
            before = lab.files();
        },
        || panic!("a refused copy must not reach publishing"),
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains(why), "{error}");
    assert!(!Path::new(&target).exists());
    before.retain(|n| !n.starts_with(".quipu-restore-"));
    assert_eq!(lab.files(), before, "no partial output");
}

#[test]
fn a_source_that_changes_after_the_check_leaves_no_output() {
    let legacy = |lab: &Lab| {
        let path = lab.path("source.db");
        drop(Store::open(&path).unwrap());
        path
    };
    let enforced = |lab: &Lab| lab.enforced("source.db").0;
    refuses_after(false, "--independent-recovery", legacy, |_, source| {
        Store::adopt(source).unwrap();
    });
    for independent in [false, true] {
        refuses_after(independent, "enroll", legacy, |_, source| {
            rusqlite::Connection::open(source)
                .unwrap()
                .execute_batch("CREATE TABLE ownership_handoff_enrollment(payload TEXT)")
                .unwrap();
        });
    }
    refuses_after(true, "already reserved", enforced, |lab, source| {
        let held = Store::open(source).unwrap();
        let (id, epoch) = (held.store_id().unwrap(), held.log_epoch().unwrap());
        Store::transfer_local(source, &lab.path("owner.db"), &id, &epoch).unwrap();
    });
}

#[test]
fn a_destination_created_by_someone_else_is_never_replaced_or_removed() {
    let lab = Lab::new();
    let (source, _held) = lab.enforced("source.db");
    let target = lab.path("target.db");
    let theirs = || {
        std::fs::write(&target, b"another writer").unwrap();
        std::fs::write(format!("{target}.ownership.json"), b"their record").unwrap();
    };
    let intact = || {
        assert_eq!(std::fs::read(&target).unwrap(), b"another writer");
        let record = std::fs::read(format!("{target}.ownership.json")).unwrap();
        assert_eq!(record, b"their record");
        assert!(!lab.files().iter().any(|n| n.starts_with(".quipu-restore-")));
    };
    // It appears while the copy is being made, then again just before publish.
    super::restore(&source, &target, true, theirs, || {}).unwrap_err();
    intact();
    std::fs::remove_file(&target).unwrap();
    super::restore(&source, &target, true, || {}, theirs).unwrap_err();
    intact();
    // Present from the start, including as a dangling symlink.
    assert!(Store::restore_independent(&source, &target).is_err());
    intact();
    let link = lab.path("dangling.db");
    std::os::unix::fs::symlink(lab.path("nowhere.db"), &link).unwrap();
    assert!(Store::restore_independent(&source, &link).is_err());
    assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
    assert!(!Path::new(&lab.path("nowhere.db")).exists());
}

/// The process umask is left alone. Under an ordinary one (0002 or 0022) a
/// default directory would grant group or other access and fail here.
#[test]
fn the_staging_directory_is_owner_only_while_it_holds_the_copy() {
    use std::os::unix::fs::PermissionsExt;
    let lab = Lab::new();
    let (source, _held) = lab.enforced("source.db");
    let private = || {
        let staging: Vec<_> = std::fs::read_dir(lab.0.path())
            .unwrap()
            .map(|e| e.unwrap())
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with(".quipu-restore-")
            })
            .collect();
        assert_eq!(staging.len(), 1);
        let mode = staging[0].metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "group or other access: {mode:o}");
    };
    // Before anything is copied into it, and again when the copy is complete.
    super::restore(&source, &lab.path("target.db"), true, private, private).unwrap();
}
