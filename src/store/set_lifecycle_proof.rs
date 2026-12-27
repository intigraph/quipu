//! Read a stopped file once, then prove that it did not change since.
//!
//! A full export and digest of every member is the evidence that a file holds
//! the sealed state. Inside one process that keeps the exclusive writer lease,
//! a second full read can only repeat the first one, unless something wrote to
//! the file in between. SQLite answers that question exactly: `data_version`
//! moves when any OTHER connection commits, and `total_changes` counts every
//! row THIS connection inserted, updated or deleted, triggers included.
//!
//! The proof never replaces a read that it cannot vouch for: when a counter
//! moved, [`Proven::current`] reads every member again in full.
use crate::Result;
use crate::store::Store;
#[cfg(feature = "ownership-witness-s3")]
use crate::store::set_cutover::current_digest;
#[cfg(feature = "ownership-witness-s3")]
use std::collections::BTreeMap;

/// SQLite's change counter for commits by any OTHER connection to this file.
pub(in crate::store) fn foreign_commits(store: &Store) -> Result<i64> {
    Ok(store
        .conn
        .query_row("PRAGMA data_version", [], |r| r.get(0))?)
}

/// Both change counters at one moment. Take it before the read it protects.
#[derive(Clone, Copy, Debug)]
pub(in crate::store) struct Watch {
    foreign: i64,
    own: u64,
}

impl Watch {
    pub(in crate::store) fn start(store: &Store) -> Result<Self> {
        Ok(Self {
            foreign: foreign_commits(store)?,
            own: store.conn.total_changes(),
        })
    }

    /// No row of this file changed since the start, by any connection, except
    /// the rows accounted for by [`Self::allow`]; the path still names it.
    pub(in crate::store) fn holds(&self, store: &Store) -> Result<bool> {
        Ok(foreign_commits(store)? == self.foreign
            && store.conn.total_changes() == self.own
            && Store::main_file_unchanged(&store.conn))
    }

    #[cfg(feature = "ownership-witness-s3")]
    pub(in crate::store) fn foreign(&self) -> i64 {
        self.foreign
    }

    /// Run a known write that inserts at most `rows` ledger rows: a fence row,
    /// or a boundary with its transaction marker. One row more than that is
    /// something else, so it stays unaccounted and [`Self::holds`] fails.
    #[cfg(feature = "ownership-witness-s3")]
    pub(in crate::store) fn allow<T>(
        &mut self,
        store: &mut Store,
        rows: u64,
        write: impl FnOnce(&mut Store) -> Result<T>,
    ) -> Result<T> {
        let before = store.conn.total_changes();
        let value = write(store)?;
        self.account(store, before, rows);
        Ok(value)
    }

    /// As [`Self::allow`], for a write that began at `before` total changes.
    pub(in crate::store) fn account(&mut self, store: &Store, before: u64, rows: u64) {
        let wrote = store.conn.total_changes() - before;
        if wrote <= rows {
            self.own += wrote;
        }
    }
}

#[cfg(feature = "ownership-witness-s3")]
/// Current-state digest of every member, from one full read of one file.
pub(in crate::store) struct Proven {
    pub(in crate::store) watch: Watch,
    digests: BTreeMap<String, String>,
    /// Full reads of the complete set so far. One, unless a proof failed.
    pub(in crate::store) reads: usize,
}

#[cfg(feature = "ownership-witness-s3")]
impl Proven {
    /// One member in memory at a time.
    pub(in crate::store) fn read(store: &Store, graphs: &[&str]) -> Result<Self> {
        let watch = Watch::start(store)?;
        let digests = graphs
            .iter()
            .map(|graph| Ok(((*graph).to_owned(), current_digest(store, graph)?)))
            .collect::<Result<_>>()?;
        Ok(Self {
            watch,
            digests,
            reads: 1,
        })
    }

    /// Digests as first read, for a caller that checks the watch itself.
    pub(in crate::store) fn digests(&self) -> &BTreeMap<String, String> {
        &self.digests
    }

    /// The digests of the file as it is now: the ones already read when both
    /// counters prove that nothing changed, otherwise a new full read.
    pub(in crate::store) fn current(&mut self, store: &Store) -> Result<&BTreeMap<String, String>> {
        if !self.watch.holds(store)? {
            let graphs: Vec<_> = self.digests.keys().map(String::as_str).collect();
            let again = Self::read(store, &graphs)?;
            *self = Self {
                reads: self.reads + 1,
                ..again
            };
        }
        Ok(&self.digests)
    }
}
