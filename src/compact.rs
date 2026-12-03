//! Data-driven IRI compaction for human- and agent-facing result surfaces.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use serde_json::{Map, Value as JsonValue};

use crate::error::Result;
use crate::store::Store;

/// Stable prefix bindings established by this store's shape history.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrefixMap(BTreeMap<String, String>);

impl PrefixMap {
    /// Replay retained shape history in load order. Both prefix names and
    /// namespaces are first-established: later sets may only add new bindings.
    /// Closed versions participate so reloads, removals and restarts do not
    /// silently rename previously published terms.
    pub fn from_store(store: &Store) -> Result<Self> {
        let mut statement = store
            .conn
            .prepare("SELECT turtle FROM shapes ORDER BY rowid")?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        let mut prefixes = Self::default();
        for row in rows {
            let turtle = row?;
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
                if !prefixes.0.contains_key(prefix)
                    && !prefixes.0.values().any(|bound| bound == namespace)
                {
                    prefixes.0.insert(prefix.into(), namespace.into());
                }
            }
        }
        Ok(prefixes)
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
