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
