//! Index reads that find nodes by name.
//!
//! The indexes cover the whole store, so the reads cost the same for one graph
//! and for hundreds. Every match keeps its graph, and [`super::shared`] uses
//! that to answer all graphs of one request from one lookup.
use std::collections::BTreeSet;

use crate::{Result, Store, Value};

/// Words that say what kind of thing is wanted, not what it is called.
const TYPE_WORDS: [&str; 4] = ["host", "service", "server", "repository"];
const LABELS: [&str; 2] = [
    "http://www.w3.org/2000/01/rdf-schema#label",
    "http://www.w3.org/2004/02/skos/core#prefLabel",
];
const MAX_NAME_BYTES: usize = 512;
/// Index entries read per probe. Names are looked up, never searched for.
const PROBE_LIMIT: usize = 1024;

pub(super) const WHOLE: &str = "query";
pub(super) const WITHOUT_TYPE: &str = "query_without_type_word";

/// `(node, graph)` pairs: the node has the name through a fact of that graph,
/// or has the name as its IRI and a fact in that graph.
pub(super) type Matches = BTreeSet<(i64, i64)>;

/// The names a query can stand for: all of it, or all but one type word.
pub(super) fn names(query: &str) -> Vec<(String, &'static str)> {
    if query.len() > MAX_NAME_BYTES {
        return Vec::new();
    }
    let words: Vec<&str> = query.split_whitespace().collect();
    let is_type = |word: &str| TYPE_WORDS.iter().any(|t| t.eq_ignore_ascii_case(word));
    let mut out = Vec::new();
    if let [first, rest @ ..] = words.as_slice() {
        out.push((words.join(" "), WHOLE));
        if let [middle @ .., last] = rest {
            if is_type(last) {
                let name = std::iter::once(first).chain(middle).copied();
                out.push((name.collect::<Vec<_>>().join(" "), WITHOUT_TYPE));
            }
            if is_type(first) {
                out.push((rest.join(" "), WITHOUT_TYPE));
            }
        }
    }
    out
}

fn fold(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Spellings that an exact, case-sensitive index seek can answer.
fn spellings(name: &str) -> Vec<String> {
    let lower = name.to_lowercase();
    let mut chars = lower.chars();
    let capital = chars
        .next()
        .map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect());
    let mut out = vec![name.to_owned(), name.to_uppercase(), capital, lower];
    out.sort();
    out.dedup();
    out
}

pub(super) fn local_part(iri: &str) -> &str {
    iri.rsplit(['/', '#', ':']).next().unwrap_or(iri)
}

/// Fact visibility at `?2`, the instant if there is one. Current visibility
/// stays literal so SQLite can use its partial indexes.
fn visible(at: Option<&str>) -> &'static str {
    if at.is_some() {
        "op=1 AND valid_from<=?2 AND (valid_to IS NULL OR valid_to>?2)"
    } else {
        "op=1 AND valid_to IS NULL AND ?2 IS NULL"
    }
}

pub(super) struct Lookup<'a> {
    pub store: &'a Store,
    /// Graphs whose facts count, ascending.
    pub graphs: &'a [i64],
    pub at: Option<&'a str>,
    pub keyword_index: bool,
}

impl Lookup<'_> {
    /// Nodes whose label or last IRI part is `name`, with their graphs.
    pub(super) fn find(&self, name: &str) -> Result<Matches> {
        let mut found = Matches::new();
        let spellings = spellings(name);
        for predicate in LABELS {
            for attribute in self.store.lookup_all(predicate)? {
                for spelling in &spellings {
                    let value = Value::Str(spelling.clone()).to_bytes();
                    self.labelled(attribute, &value, &mut found)?;
                }
            }
        }
        let iri_part = !name.contains([' ', '/', '#', ':']);
        if iri_part {
            for spelling in &spellings {
                let iri = format!("{}{spelling}", self.store.base_ns());
                for id in self.store.lookup_all(&iri)? {
                    self.present(id, &mut found)?;
                }
            }
        }
        if self.keyword_index && name.chars().any(char::is_alphanumeric) {
            let wanted = fold(name);
            self.indexed("label", "label", name, &mut found, |v| fold(v) == wanted)?;
            if iri_part {
                // The index holds the last part twice (as written, then split
                // into words), so the doubled phrase passes over longer names.
                // The single phrase finds a camel-case name in another case.
                for phrase in [crate::lexical::local_tokens(name), name.to_owned()] {
                    self.indexed("iri_tokens", "entity_iri", &phrase, &mut found, |v| {
                        local_part(v).to_lowercase() == wanted
                    })?;
                }
            }
        }
        Ok(found)
    }

    /// The connection for one index read, unless the request has no time left.
    fn read(&self) -> Result<&rusqlite::Connection> {
        crate::time::check_request_deadline()?;
        #[cfg(test)]
        counts::record(self.store.conn.path().unwrap_or_default());
        Ok(&self.store.conn)
    }

    fn keep(&self, node: i64, graph: i64, found: &mut Matches) {
        if self.graphs.binary_search(&graph).is_ok() {
            found.insert((node, graph));
        }
    }

    /// Seek each distinct subject of one label value. Repeated claims of the
    /// same label do not add work.
    fn labelled(&self, attribute: i64, value: &[u8], found: &mut Matches) -> Result<()> {
        use rusqlite::OptionalExtension;
        let conn = &self.store.conn;
        let mut next = conn.prepare_cached(
            "SELECT e FROM facts WHERE v=?1 AND a=?2 AND e>?3 ORDER BY e LIMIT 1",
        )?;
        let mut live = conn.prepare_cached(&format!(
            "SELECT g FROM facts WHERE e=?1 AND a=?3 AND v=?4 AND {}",
            visible(self.at)
        ))?;
        let mut after = i64::MIN;
        for _ in 0..PROBE_LIMIT {
            self.read()?;
            let Some(node) = next
                .query_row(rusqlite::params![value, attribute, after], |r| r.get(0))
                .optional()?
            else {
                break;
            };
            after = node;
            let mut graphs = live.query(rusqlite::params![node, self.at, attribute, value])?;
            while let Some(row) = graphs.next()? {
                self.keep(node, row.get(0)?, found);
            }
        }
        Ok(())
    }

    /// The graphs that hold any fact about `node`, by one seek for each graph.
    fn present(&self, node: i64, found: &mut Matches) -> Result<()> {
        let mut graphs = self.read()?.prepare_cached(&format!(
            "SELECT value FROM json_each(?3) \
             WHERE EXISTS(SELECT 1 FROM facts WHERE e=?1 AND g=value AND {})",
            visible(self.at)
        ))?;
        let selected = serde_json::json!(self.graphs).to_string();
        let mut graphs = graphs.query(rusqlite::params![node, self.at, selected])?;
        while let Some(row) = graphs.next()? {
            found.insert((node, row.get(0)?));
        }
        Ok(())
    }

    /// Read keyword index entries whose `column` starts with `phrase`, keep
    /// those whose stored `field` is the whole name, and check their facts.
    fn indexed(
        &self,
        column: &str,
        field: &str,
        phrase: &str,
        found: &mut Matches,
        is_name: impl Fn(&str) -> bool,
    ) -> Result<()> {
        let conn = self.read()?;
        // Current entity documents have negative row ids. They describe the
        // present, so a historical request reads assertions only.
        let rows = if self.at.is_some() { "AND rowid>0" } else { "" };
        let mut entries = conn.prepare_cached(&format!(
            "SELECT rowid,{field} FROM lexical_fts WHERE lexical_fts MATCH ?1 {rows} LIMIT ?2"
        ))?;
        let expression = format!("{{{column}}} : ^\"{}\"", phrase.replace('"', "\"\""));
        let entries = entries
            .query_map(rusqlite::params![expression, PROBE_LIMIT as i64], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut fact = conn.prepare_cached(&format!(
            "SELECT e,g FROM facts WHERE rowid=?1 AND {}",
            visible(self.at)
        ))?;
        for (row, value) in entries {
            if !value.is_some_and(|value| is_name(&value)) {
                continue;
            }
            self.read()?;
            let mut rows = fact.query(rusqlite::params![row.abs(), self.at])?;
            if let Some(row) = rows.next()? {
                self.keep(row.get(0)?, row.get(1)?, found);
            }
        }
        Ok(())
    }
}

/// Index reads for names per database, across reader threads.
#[cfg(test)]
pub(crate) mod counts {
    use std::collections::HashMap;
    use std::sync::{LazyLock, Mutex};
    static COUNTS: LazyLock<Mutex<HashMap<String, usize>>> = LazyLock::new(Default::default);
    pub(crate) fn reset(path: &str) {
        COUNTS.lock().unwrap().insert(path.to_owned(), 0);
    }
    pub(super) fn record(path: &str) {
        if let Some(count) = COUNTS.lock().unwrap().get_mut(path) {
            *count += 1;
        }
    }
    pub(crate) fn finish(path: &str) -> usize {
        COUNTS.lock().unwrap().remove(path).unwrap()
    }
}
