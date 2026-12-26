//! One name lookup for all graphs of a request.
//!
//! A search over several graphs runs one reader per graph, but finding a name
//! reads indexes over the whole store. The first reader looks the names up for
//! every graph of the request. The others wait for it within the request budget
//! and take the matches in their own graph.
//!
//! Only readers of one committed state share a lookup. If a commit lands while
//! the request runs, the readers that start after it share a new lookup.
use std::sync::{Arc, Mutex};

use super::lookup::{Lookup, Matches, names};
use crate::snapshot_pin::{SnapshotPin, acquire};
use crate::{Error, Result, Store};

/// Matches for each name that a query can stand for, in [`names`] order.
pub(super) type Found = Arc<Vec<(&'static str, Matches)>>;

#[derive(PartialEq)]
struct Key {
    version: i64,
    query: String,
    valid_at: Option<String>,
    /// Graphs of one request can differ in this: it follows their ranking.
    keyword_index: bool,
}

pub(crate) struct SharedNames {
    pin: Arc<SnapshotPin>,
    /// Every selected graph, ascending.
    graphs: Vec<i64>,
    done: Mutex<Vec<(Key, std::result::Result<Found, String>)>>,
}

/// Detaches the reader when its search ends, however it ends.
pub(crate) struct Attachment<'a>(&'a Store);

impl Drop for Attachment<'_> {
    fn drop(&mut self) {
        self.0.shared_names.take();
    }
}

impl SharedNames {
    pub(crate) fn new(pin: Arc<SnapshotPin>, graphs: &[i64]) -> Arc<Self> {
        let mut graphs = graphs.to_vec();
        graphs.sort_unstable();
        Arc::new(Self {
            pin,
            graphs,
            done: Mutex::default(),
        })
    }

    /// The store's version now. Read it before a reader opens its snapshot.
    pub(crate) fn version(&self) -> Option<i64> {
        self.pin.current()
    }

    /// Share with `reader` only if its snapshot is the state at `version`.
    pub(crate) fn attach<'a>(
        self: &Arc<Self>,
        reader: &'a Store,
        version: i64,
    ) -> Option<Attachment<'a>> {
        if reader.shared_names.borrow().is_some() || !self.pin.holds_version(reader, version) {
            return None;
        }
        reader
            .shared_names
            .replace(Some((Arc::clone(self), version)));
        Some(Attachment(reader))
    }

    /// The finished lookup for `key`, or `compute`'s, kept for the others.
    ///
    /// A failure is kept too. Otherwise every graph would repeat the lookup
    /// that just failed, which costs most when the store is already slow.
    fn get(&self, key: Key, compute: impl Fn(&[i64]) -> Result<Found>) -> Result<Option<Found>> {
        let Some(mut done) = acquire(&self.done)? else {
            if self.done.is_poisoned() {
                return Err(Error::Store("shared name lookup panicked".into()));
            }
            // This caller has no budget, so it must not wait.
            return Ok(None);
        };
        if let Some((_, outcome)) = done.iter().find(|(done, _)| *done == key) {
            return match outcome {
                Ok(found) => Ok(Some(Arc::clone(found))),
                Err(error) => Err(Error::Store(format!("shared name lookup failed: {error}"))),
            };
        }
        let outcome = compute(&self.graphs);
        let kept = match &outcome {
            Ok(found) => Ok(Arc::clone(found)),
            Err(error) => Err(error.to_string()),
        };
        done.push((key, kept));
        outcome.map(Some)
    }
}

/// Matches for `query`'s names in at least the graphs `own` (ascending). A
/// shared answer also holds matches in the other graphs of the request.
pub(super) fn find(
    store: &Store,
    query: &str,
    own: &[i64],
    at: Option<&str>,
    keyword_index: bool,
) -> Result<Found> {
    crate::time::check_request_deadline()?;
    let compute = |graphs: &[i64]| -> Result<Found> {
        let lookup = Lookup {
            store,
            graphs,
            at,
            keyword_index,
        };
        let found = names(query)
            .into_iter()
            .map(|(name, how)| Ok((how, lookup.find(&name)?)))
            .collect::<Result<_>>()?;
        Ok(Arc::new(found))
    };
    let shared = store.shared_names.borrow().clone();
    if let Some((shared, version)) = shared
        && own.iter().all(|g| shared.graphs.binary_search(g).is_ok())
    {
        let key = Key {
            version,
            query: query.to_owned(),
            valid_at: at.map(str::to_owned),
            keyword_index,
        };
        if let Some(found) = shared.get(key, compute)? {
            return Ok(found);
        }
    }
    compute(own)
}

#[cfg(test)]
#[path = "shared_tests.rs"]
mod tests;
