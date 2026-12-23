//! Load the shared vector copy before a server takes traffic.
//!
//! The copy is otherwise built by the first search that needs it, inside that
//! request's budget. A build that outlasts the budget is discarded, so the
//! next search starts again, and searches arriving meanwhile stop waiting
//! after two seconds and each read every vector from `SQLite` themselves.
use std::time::Duration;

use crate::time::Stopwatch;
use crate::{Result, Store};

/// What [`Store::warm_vector_search`] left behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VectorWarm {
    /// The shared copy is off, or another backend owns the vectors.
    Disabled,
    /// The store has no current vector, so there is nothing to load.
    Empty,
    /// The copy cannot serve this store (no epoch schema, mixed dimensions);
    /// searches scan `SQLite` as before.
    Unavailable,
    /// The copy is loaded and one search has been answered from it.
    Ready {
        /// Current vectors in the copy.
        rows: usize,
        /// Time to build the copy, or to confirm one already current.
        load: Duration,
        /// Time for the search that followed.
        search: Duration,
    },
}

impl Store {
    /// Build the shared vector copy on this connection, then answer one
    /// semantic search through the ordinary search path, unrecorded as a call.
    ///
    /// Run it without a request deadline, before serving: it reads every
    /// current embedding. The copy belongs to the process, so any connection to
    /// the same database then uses it. It reads committed rows only.
    ///
    /// # Errors
    /// Any read or search failure. The caller can still serve; searches then
    /// build the copy themselves.
    pub fn warm_vector_search(&self) -> Result<VectorWarm> {
        if !self.search_config().shared_vector_copy || !self.has_sqlite_vector_backend() {
            return Ok(VectorWarm::Disabled);
        }
        let Some(probe) = self.any_current_embedding()? else {
            return Ok(VectorWarm::Empty);
        };
        let load = Stopwatch::start();
        let Some(rows) = self.load_current_copy()? else {
            return Ok(VectorWarm::Unavailable);
        };
        let load = load.elapsed();
        let search = Stopwatch::start();
        crate::mcp::tools::search::single_search(self, &serde_json::json!({ "embedding": probe }))?;
        Ok(VectorWarm::Ready {
            rows,
            load,
            search: search.elapsed(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::VectorWarm;
    use crate::Store;
    use crate::vector::KnowledgeVectorStore;
    use crate::vector::current_cache::BUILDS;

    fn builds() -> usize {
        BUILDS.with(std::cell::Cell::get)
    }

    fn file_store(dir: &tempfile::TempDir, rows: usize) -> String {
        let path = dir.path().join("store.db").to_str().unwrap().to_owned();
        let store = Store::open(&path).unwrap();
        for n in 0..rows {
            let id = store.intern(&format!("urn:warm:{n}")).unwrap();
            let vector = [1.0, n as f32, 0.5];
            store.embed_entity(id, "e", &vector, "2026-01-01").unwrap();
        }
        path
    }

    #[test]
    fn the_first_search_after_warming_builds_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = file_store(&dir, 40);
        let warmed = Store::open_read_only(&path).unwrap();
        let before = builds();
        assert!(matches!(
            warmed.warm_vector_search().unwrap(),
            VectorWarm::Ready { rows: 40, .. }
        ));
        assert_eq!(builds() - before, 1);
        // The warming connection is gone before the server takes requests.
        drop(warmed);
        let mut reader = Store::open_read_only(&path).unwrap();
        let ranked = reader.vector_search(&[1.0, 2.0, 0.5], 5, None).unwrap();
        assert_eq!(builds() - before, 1, "another connection reuses the copy");
        reader.search_config_mut().shared_vector_copy = false;
        let scanned = reader.vector_search(&[1.0, 2.0, 0.5], 5, None).unwrap();
        let key = |rows: &[crate::vector::VectorMatch]| {
            rows.iter()
                .map(|r| (r.entity_id, r.score.to_bits()))
                .collect::<Vec<_>>()
        };
        assert_eq!(key(&ranked), key(&scanned));
    }

    #[test]
    fn a_store_the_copy_cannot_serve_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let path = file_store(&dir, 0);
        let mut store = Store::open(&path).unwrap();
        assert_eq!(store.warm_vector_search().unwrap(), VectorWarm::Empty);
        for (n, vector) in [vec![1.0f32, 2.0], vec![1.0, 2.0, 3.0]].iter().enumerate() {
            let id = store.intern(&format!("urn:mixed:{n}")).unwrap();
            store.embed_entity(id, "e", vector, "2026-01-01").unwrap();
        }
        assert_eq!(store.warm_vector_search().unwrap(), VectorWarm::Unavailable);
        store.search_config_mut().shared_vector_copy = false;
        assert_eq!(store.warm_vector_search().unwrap(), VectorWarm::Disabled);
    }

    #[test]
    fn a_failed_load_leaves_the_next_search_working() {
        let dir = tempfile::tempdir().unwrap();
        let path = file_store(&dir, 40);
        let store = Store::open_read_only(&path).unwrap();
        let expired =
            crate::time::set_request_deadline(Some(crate::time::Deadline::after_millis(0)));
        assert!(store.warm_vector_search().is_err());
        drop(expired);
        assert_eq!(
            store
                .vector_search(&[1.0, 2.0, 0.5], 5, None)
                .unwrap()
                .len(),
            5
        );
    }
}
