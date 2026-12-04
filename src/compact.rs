//! Data-driven IRI compaction for human- and agent-facing result surfaces.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use serde_json::{Map, Value as JsonValue};

use crate::error::Result;
use crate::store::Store;

/// Stable prefix bindings established by this store's shape history.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrefixMap(BTreeMap<String, String>);

/// [`PrefixMap::from_store`]'s memo: the bindings and the committed shape
/// history they were replayed from.
#[derive(Debug, Clone)]
pub struct PrefixCache {
    count: i64,
    max_rowid: i64,
    prefixes: PrefixMap,
}

impl PrefixMap {
    /// Replay retained shape history in load order. Both prefix names and
    /// namespaces are first-established: later sets may only add new bindings.
    /// Closed versions participate so reloads, removals and restarts do not
    /// silently rename previously published terms.
    ///
    /// Result surfaces call this on every response, so the replay is memoized
    /// on the store. `shapes` is append-only (a load closes the prior row and
    /// inserts a new one; a removal only closes), so the committed history is
    /// identified by its row count and highest rowid. An unchanged history
    /// costs one aggregate read; appended rows are replayed incrementally,
    /// which is exact because bindings are first-established in rowid order.
    /// Anything else (fewer rows, or a gap below the cached high-water mark)
    /// replays the whole history. The memo is only stored outside an open
    /// transaction, so it never records rows a rollback could discard.
    pub fn from_store(store: &Store) -> Result<Self> {
        let (count, max_rowid): (i64, i64) = store.conn.query_row(
            "SELECT COUNT(*), COALESCE(MAX(rowid), 0) FROM shapes",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let cached = store.prefix_cache.borrow().clone();
        let (mut prefixes, after, replayed_base) = match cached {
            Some(cache) if cache.count == count && cache.max_rowid == max_rowid => {
                return Ok(cache.prefixes);
            }
            Some(cache) if count > cache.count && max_rowid > cache.max_rowid => {
                (cache.prefixes, cache.max_rowid, cache.count)
            }
            _ => (Self::default(), 0, 0),
        };
        let replayed = prefixes.replay_after(store, after)?;
        if after > 0 && replayed_base + replayed != count {
            // A row below the high-water mark changed; start over.
            prefixes = Self::default();
            prefixes.replay_after(store, 0)?;
        }
        if store.conn.is_autocommit() {
            *store.prefix_cache.borrow_mut() = Some(PrefixCache {
                count,
                max_rowid,
                prefixes: prefixes.clone(),
            });
        }
        Ok(prefixes)
    }

    /// Apply the declarations of every shape row after `rowid`, in load
    /// order, returning how many rows were read.
    fn replay_after(&mut self, store: &Store, rowid: i64) -> Result<i64> {
        let mut statement = store
            .conn
            .prepare("SELECT turtle FROM shapes WHERE rowid > ?1 ORDER BY rowid")?;
        let rows = statement.query_map([rowid], |row| row.get::<_, String>(0))?;
        let mut read = 0;
        for row in rows {
            let turtle = row?;
            read += 1;
            #[cfg(test)]
            REPLAYED_ROWS.with(|n| n.set(n.get() + 1));
            let mut parser = oxttl::TurtleParser::new().for_slice(turtle.as_bytes());
            // Only actual Turtle declarations count; comments and SHACL's
            // embedded SPARQL literals are deliberately opaque to this parser.
            for triple in parser.by_ref() {
                triple.map_err(|e| crate::Error::InvalidValue(format!("prefix Turtle: {e}")))?;
            }
            let mut declarations = parser.prefixes().collect::<Vec<_>>();
            // Preserve the previous shortest-prefix choice for aliases first
            // established together, independent of the parser's map order.
            declarations.sort_by_key(|(prefix, _)| (prefix.len(), *prefix));
            for (prefix, namespace) in declarations {
                if !self.0.contains_key(prefix) && !self.0.values().any(|bound| bound == namespace)
                {
                    self.0.insert(prefix.into(), namespace.into());
                }
            }
        }
        Ok(read)
    }

    /// Compact an IRI when a loaded prefix matches; unknown namespaces stay full.
    #[must_use]
    pub fn compact(&self, iri: &str) -> String {
        self.0
            .iter()
            .filter_map(|(prefix, namespace)| {
                iri.strip_prefix(namespace).and_then(|local| {
                    is_safe_local(local).then(|| (namespace.len(), format!("{prefix}:{local}")))
                })
            })
            .min_by_key(|(length, compact)| {
                let prefix_len = compact.find(':').unwrap_or(compact.len());
                (Reverse(*length), prefix_len, compact.clone())
            })
            .map_or_else(|| iri.to_string(), |(_, compact)| compact)
    }

    /// JSON-LD context object containing the stable prefix bindings.
    #[must_use]
    pub fn json_ld_context(&self) -> JsonValue {
        JsonValue::Object(
            self.0
                .iter()
                .map(|(prefix, iri)| (prefix.clone(), JsonValue::String(iri.clone())))
                .collect::<Map<_, _>>(),
        )
    }

    /// Expand a compact IRI, used to prove compaction round-trips losslessly.
    #[must_use]
    pub fn expand(&self, value: &str) -> String {
        value
            .split_once(':')
            .and_then(|(prefix, local)| self.0.get(prefix).map(|ns| format!("{ns}{local}")))
            .unwrap_or_else(|| value.to_string())
    }
}

#[cfg(test)]
thread_local! {
    /// Shape rows parsed by [`PrefixMap::replay_after`] on this thread.
    static REPLAYED_ROWS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn is_safe_local(local: &str) -> bool {
    !local.is_empty()
        && local
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b'~'))
}

#[cfg(test)]
#[path = "compact_tests.rs"]
mod stability_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loaded_prefix_compacts_and_round_trips_while_unknown_stays_full() {
        let mut store = Store::open_in_memory().unwrap();
        store
            .load_shapes(
                "test",
                "@prefix ex: <http://example.org/> .\n@prefix sh: <http://www.w3.org/ns/shacl#> .",
                "2026-09-03T00:00:00Z",
            )
            .unwrap();
        let prefixes = PrefixMap::from_store(&store).unwrap();
        let iri = "http://example.org/alice";
        assert_eq!(prefixes.compact(iri), "ex:alice");
        assert_eq!(prefixes.expand(&prefixes.compact(iri)), iri);
        assert_eq!(
            prefixes.compact("http://example.org/nested/alice"),
            "http://example.org/nested/alice"
        );
        assert_eq!(
            prefixes.compact("https://unknown.example/x"),
            "https://unknown.example/x"
        );

        store
            .load_shapes(
                "alias",
                "@prefix example: <http://example.org/> .",
                "2026-09-03T00:00:01Z",
            )
            .unwrap();
        assert_eq!(
            PrefixMap::from_store(&store).unwrap().compact(iri),
            "ex:alice"
        );
    }
}
