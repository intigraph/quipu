//! Only release verified, closed scratch stores after syncing the raw rows.
//! An interrupted case leaves its private directory for inspection.
use super::*;

// Preflight the next copy against the entire private run, including raw
// output and sidecars. The supervisor still guards growth and shared drift.
fn scratch_bytes(root: &Path) -> u64 {
    std::fs::read_dir(root).unwrap().fold(0u64, |total, entry| {
        let entry = entry.unwrap();
        let metadata = entry.metadata().unwrap();
        let bytes = if metadata.is_dir() {
            scratch_bytes(&entry.path())
        } else {
            assert!(metadata.is_file(), "unexpected fixture entry");
            metadata.len()
        };
        total.checked_add(bytes).unwrap()
    })
}

fn projected_bytes(root: &Path, seed: &Path) -> u64 {
    let used = scratch_bytes(root);
    used.saturating_add(seed.metadata().unwrap().len())
}

fn copy_arm(root: &Path, seed: &Path, destination: &Path, limit: u64) {
    assert!(
        projected_bytes(root, seed) < limit,
        "fixture copy would exhaust disk budget"
    );
    std::fs::copy(seed, destination).unwrap();
}

impl Material {
    pub(super) fn new(root: &Path) -> Self {
        let dir = tempfile::tempdir_in(root).unwrap().keep();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        Self {
            path: dir.join("on.db"),
            dir,
            auth: Authenticator::es256(),
            captures: Vec::new(),
        }
    }

    pub(super) fn pair(&self, seed: Store, retained: usize) -> ([PathBuf; 2], [Store; 2]) {
        let off = self.dir.join("off");
        std::fs::create_dir(&off).unwrap();
        let paths = [off.join("off.db"), self.path.clone()];
        if retained == 0 {
            seed.conn
                .execute("VACUUM INTO ?1", [self.path.to_str().unwrap()])
                .unwrap();
        }
        // For the index case the seed is already ON. Close it before
        // copying so both arms start with identical physical layouts.
        drop(seed);
        let wal = self.path.with_extension("db-wal");
        assert!(!wal.try_exists().unwrap() || wal.metadata().unwrap().len() == 0);
        copy_arm(
            self.dir.parent().unwrap(),
            &self.path,
            &paths[0],
            2 * 1024 * 1024 * 1024,
        );
        let stores = paths.each_ref().map(|path| {
            let mut store = Store::open(path.to_str().unwrap()).unwrap();
            store.set_base_ns(crate::namespace::DEFAULT_BASE_NS);
            assert_eq!(receipt_count(&store), retained);
            store
        });
        (paths, stores)
    }

    pub(super) fn release_off(&self, out: &std::fs::File, expected: usize) {
        {
            let store = Store::open(self.path.to_str().unwrap()).unwrap();
            assert_eq!(self.captures.len(), expected);
            assert_eq!(receipt_count(&store), expected);
            for capture in &self.captures {
                capture.verify_receipt(&store, 1).unwrap();
            }
        }
        out.sync_all().unwrap();
        std::fs::remove_dir_all(self.dir.join("off")).unwrap();
    }

    pub(super) fn release(self, out: &std::fs::File) {
        out.sync_all().unwrap();
        std::fs::remove_dir_all(self.dir).unwrap();
    }
}

fn receipt_count(store: &Store) -> usize {
    let count: i64 = store
        .conn
        .query_row("SELECT count(*) FROM attest_receipts", [], |r| r.get(0))
        .unwrap();
    usize::try_from(count).unwrap()
}

#[test]
fn only_verified_on_survives_until_index_pair_reuses_it() {
    let root = tempfile::tempdir().unwrap();
    let out = tempfile::tempfile_in(root.path()).unwrap();
    let mut fixture = Material::new(root.path());
    let mut seed = ready(&fixture.auth);
    let challenge = seed.attest_challenge(&proposal("retained")).unwrap();
    let signed = sign(&fixture.auth, &challenge, 1);
    let (paths, mut stores) = fixture.pair(seed, 0);
    let observer = Arc::new(Observer::prepare_native_capture(&stores[1], 1).unwrap());
    {
        let _armed = Armed::new(observer.clone());
        stores[1]
            .attest_commit(&challenge.nonce, &signed.as_assertion())
            .unwrap();
    }
    drop(stores);
    let Read::Capture(capture) = observer.try_take_native() else {
        panic!("missing capture")
    };
    fixture.captures.push(*capture);
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| fixture.release_off(&out, 2)))
            .is_err()
    );
    assert!(paths.iter().all(|p| p.exists()));
    fixture.release_off(&out, 1);
    assert!(!paths[0].exists());
    let seed = Store::open(paths[1].to_str().unwrap()).unwrap();
    let (index_paths, stores) = fixture.pair(seed, 1);
    assert_eq!(paths, index_paths);
    for store in &stores {
        fixture.captures[0].verify_receipt(store, 1).unwrap();
    }
    drop(stores);
    fixture.release(&out);
    assert!(paths.iter().all(|p| !p.exists()));
}

#[test]
fn copy_budget_includes_other_run_artifacts() {
    let root = tempfile::tempdir().unwrap();
    let case = tempfile::tempdir_in(root.path()).unwrap();
    let seed = case.path().join("on.db");
    std::fs::write(&seed, b"seed").unwrap();
    assert_eq!(projected_bytes(root.path(), &seed), 8);
    std::fs::write(root.path().join("expanded.jsonl"), b"{}").unwrap();
    let off = case.path().join("off.db");
    assert!(std::panic::catch_unwind(|| copy_arm(root.path(), &seed, &off, 10)).is_err());
    assert!(!off.exists());
    copy_arm(root.path(), &seed, &off, 11);
    assert_eq!(scratch_bytes(root.path()), 10);
}
