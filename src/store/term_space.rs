//! Fresh writable term-space selection and durable home reservations.
use super::Store;
use crate::{Error, Result};

pub(super) fn validate(space: i64) -> Result<()> {
    if !(0..=super::respace::MAX_SPACE).contains(&space) {
        return Err(Error::Store(format!("term space {space} is out of range")));
    }
    Ok(())
}

impl Store {
    /// Create a new writable disk store in `space`, refusing an existing file.
    /// Select the space before initialization, so bootstrap terms also belong
    /// to it. Coordinate explicit spaces across independently created stores.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn create_in_space(path: &str, space: i64) -> Result<Self> {
        use std::{fs::OpenOptions, io::Write};
        validate(space)?;
        // Prepare the complete empty store in memory before publishing bytes.
        // create_new never follows a symlink or overwrites an existing store.
        let seed = Self::init_fresh_in_space(rusqlite::Connection::open_in_memory()?, space)?;
        let image = seed.serialize_db()?;
        for suffix in ["-wal", "-shm", "-journal", ".writer-lease"] {
            match std::fs::symlink_metadata(format!("{path}{suffix}")) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                _ => return Err(Error::Store("new store has an existing sidecar".into())),
            }
        }
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(path)
            .map_err(|e| Error::Store(e.to_string()))?;
        file.write_all(&image)
            .map_err(|e| Error::Store(e.to_string()))?;
        file.sync_all().map_err(|e| Error::Store(e.to_string()))?;
        drop(file);
        Self::open(path)
    }

    /// Reserve the next unused nonzero space in this home's registry.
    /// Reservations are never recycled, including after failed materialization:
    /// a file might have escaped before a failure was observed. Independent
    /// home registries are separate allocation domains.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn allocate_term_space(&mut self, label: &str) -> Result<i64> {
        self.ownership_operation(|store| {
            let tx = rusqlite::Transaction::new_unchecked(
                &store.conn,
                rusqlite::TransactionBehavior::Immediate,
            )?;
            let mut occupied = store
                .conn
                .prepare("SELECT space FROM term_spaces")?
                .query_map([], |r| r.get::<_, i64>(0))?
                .collect::<std::result::Result<std::collections::BTreeSet<_>, _>>()?;
            for attachment in &store.attachments {
                occupied.insert(super::attach::attached_term_space(
                    &store.conn,
                    &attachment.alias,
                )?);
            }
            let space = (1..=super::respace::MAX_SPACE)
                .find(|s| !occupied.contains(s))
                .ok_or_else(|| Error::Store("home term spaces exhausted".into()))?;
            store.conn.execute(
                "INSERT INTO term_spaces (space, db, local) VALUES (?1, ?2, 0)",
                rusqlite::params![space, label],
            )?;
            tx.commit()?;
            Ok(space)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::SPACE_SIZE;

    #[test]
    fn writable_spaces_include_bootstrap_and_survive_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        let path = path.to_str().unwrap();
        let store = Store::create_in_space(path, 7).unwrap();
        assert_eq!(store.local_term_space().unwrap(), 7);
        let first = store.intern("urn:example:first").unwrap();
        assert!(first > 7 * SPACE_SIZE && first < 8 * SPACE_SIZE);
        assert!(store.meta_graph_id().unwrap() > 7 * SPACE_SIZE);
        assert!(Store::create_in_space(path, 8).is_err());
        drop(store);
        let store = Store::open(path).unwrap();
        assert_eq!(store.lookup("urn:example:first").unwrap(), Some(first));
        assert!(store.intern("urn:example:later").unwrap() > first);
        assert_eq!(store.local_term_space().unwrap(), 7);
        for space in [-1, super::super::respace::MAX_SPACE + 1] {
            assert!(Store::create_in_space("unused.db", space).is_err());
        }
    }

    #[test]
    fn home_reservations_are_durable_and_distinct() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("home.db");
        let path = path.to_str().unwrap();
        let mut home = Store::open(path).unwrap();
        assert_eq!(home.allocate_term_space("first").unwrap(), 1);
        assert_eq!(home.allocate_term_space("second").unwrap(), 2);
        drop(home);
        let mut home = Store::open(path).unwrap();
        assert_eq!(home.allocate_term_space("third").unwrap(), 3);
        assert_eq!(home.local_term_space().unwrap(), 0);
    }

    #[test]
    fn concurrent_home_allocations_and_attached_spaces_do_not_collide() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("home.db");
        let path = path.to_str().unwrap();
        Store::open(path).unwrap();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let workers = (0..2)
            .map(|_| {
                let path = path.to_owned();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    let mut store = Store::open(&path).unwrap();
                    barrier.wait();
                    store.allocate_term_space("parallel").unwrap()
                })
            })
            .collect::<Vec<_>>();
        let mut spaces = workers
            .into_iter()
            .map(|w| w.join().unwrap())
            .collect::<Vec<_>>();
        spaces.sort();
        assert_eq!(spaces, [1, 2]);
        let layer = dir.path().join("layer.db");
        Store::create_in_space(layer.to_str().unwrap(), 3).unwrap();
        let mut store = Store::open_with_attachments(
            path,
            &[super::super::attach::Attachment::read_only(
                "layer",
                layer.to_str().unwrap(),
            )],
        )
        .unwrap();
        assert_eq!(store.allocate_term_space("skip-attached").unwrap(), 4);
    }
}
