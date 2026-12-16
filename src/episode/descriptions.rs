//! Last-write-wins node descriptions with lossless episode provenance.

use crate::error::{Error, Result};
use crate::namespace;
use crate::store::{Datum, Store, claim_values};
use crate::types::{Op, Value};
use std::collections::{HashMap, HashSet};

use super::{Episode, address::resolved_node_iri};

pub(super) fn current_content_hash(
    store: &Store,
    ep_iri: &str,
    base_ns: &str,
    graph: Option<&str>,
) -> Result<Option<String>> {
    let pattern = in_graph(&format!("<{ep_iri}> <{base_ns}contentHash> ?h"), graph);
    let query = format!("SELECT ?h WHERE {{ {pattern} }} LIMIT 1");
    let result = crate::sparql::query(store, &query)?;
    Ok(result.rows().first().and_then(|row| match row.get("h") {
        Some(Value::Str(s)) => Some(s.clone()),
        _ => None,
    }))
}

/// Scope a pattern to the episode's named graph; `None` is ROOT, as before.
///
/// An episode written into a named graph keeps its activity (contentHash,
/// generatedAtTime, provenance) in THAT graph. An unscoped lookup reads ROOT
/// only, so it never found the hash: every byte-identical re-post was a full
/// write reported `created`, and each left another `generatedAtTime` behind
/// (aegis-z1i5on; 160,247 values on 25,213 activities in one plane).
fn in_graph(pattern: &str, graph: Option<&str>) -> String {
    match graph {
        Some(g) => format!("GRAPH <{g}> {{ {pattern} }}"),
        None => pattern.to_string(),
    }
}

/// Is a content-hash match really "it is already there"? (aegis-7oswq4)
///
/// The hash lives on the episode ACTIVITY node and survives the retraction of
/// the entities that episode generated, so a match alone says "this content was
/// ingested once", not "this content is in the store". A re-post after a
/// cleanup therefore short-circuited to `unchanged` with nothing in the graph —
/// and `unchanged` is the signal the crew rulebook documents as "it was already
/// there", the gate for labelling a source bead ingested. Measured 2026-09-12:
/// 200 retracted entities, re-post returned `outcome: unchanged, count: 0,
/// tx_id: 0`, and a control-gated read-back found 0.
///
/// So a hash match must ALSO find the generated entities still present. The
/// test is strict — at least as many distinct entities as the episode declares,
/// not merely one — because a PARTIAL retraction is not "already there" either.
/// Re-writing is idempotent, so falling through to a real write is the safe
/// branch whenever presence is in doubt.
///
/// The presence query is object-bound, so `idx_vaet (v, a, e, …)` serves it,
/// and it runs only once the hash has already matched.
pub(super) fn is_unchanged(
    store: &Store,
    ep_iri: &str,
    base_ns: &str,
    graph: Option<&str>,
    episode: &Episode,
    existing_hash: &Option<String>,
    new_hash: &str,
) -> Result<bool> {
    if existing_hash.as_deref() != Some(new_hash) {
        return Ok(false);
    }
    let expected: HashSet<String> = episode
        .nodes
        .iter()
        .map(|n| resolved_node_iri(n, base_ns))
        .collect();
    if expected.is_empty() {
        return Ok(true);
    }
    let pattern = in_graph(
        &format!("?s <{}wasGeneratedBy> <{ep_iri}>", namespace::PROV),
        graph,
    );
    let query = format!("SELECT ?s WHERE {{ {pattern} }}");
    Ok(crate::sparql::query(store, &query)?.rows().len() >= expected.len())
}

/// A node that already has a label keeps it (aegis-2mx55r).
///
/// `/episode` names a node and asserts that name as its `rdfs:label`. Naming an
/// existing node by its IRI slug (`bead_reference_pattern` for the node first
/// written as `bead reference pattern`) reaches the same IRI, so the slug became
/// a SECOND label. A policy node with two labels made the share producer refuse
/// "conflicting policy definitions". Drop the new label when the entity already
/// carries a different active one in this graph; a fresh node, or one reused by
/// its existing label, is unaffected.
pub(super) fn keep_existing_node_labels(
    store: &mut Store,
    graph: i64,
    datums: &mut Vec<Datum>,
) -> Result<()> {
    let label = store.intern(&format!("{}label", namespace::RDFS))?;
    let mut labelled: Vec<i64> = datums
        .iter()
        .filter(|d| d.attribute == label && d.op == Op::Assert)
        .map(|d| d.entity)
        .collect();
    labelled.sort_unstable();
    labelled.dedup();

    let mut existing: HashMap<i64, Vec<Value>> = HashMap::new();
    for entity in labelled {
        let current: Vec<Value> = claim_values::values(store, entity, graph, Some(&[label]))?
            .into_iter()
            .map(|(_, value)| value)
            .collect();
        if !current.is_empty() {
            existing.insert(entity, current);
        }
    }
    datums.retain(|d| {
        d.attribute != label
            || d.op != Op::Assert
            || existing
                .get(&d.entity)
                .is_none_or(|current| current.contains(&d.value))
    });
    Ok(())
}

/// Reconcile explicitly revised node descriptions into the pending episode tx.
///
/// A current entity carries one `rdfs:comment`. When a later episode supplies a
/// different description, move every superseded text to the episode whose
/// `prov:wasGeneratedBy` assertion shared its original tx, then retract it from
/// the entity. Nothing is silently discarded; unattributable history refuses
/// the whole write before the transaction opens.
pub(super) fn reconcile_node_descriptions(
    store: &mut Store,
    episode: &Episode,
    base_ns: &str,
    graph: i64,
    datums: &mut Vec<Datum>,
) -> Result<()> {
    let comment_iri = format!("{}comment", namespace::RDFS);
    let comment = store.intern(&comment_iri)?;
    let generated_by = store.intern(&format!("{}wasGeneratedBy", namespace::PROV))?;
    let mut reconciled = HashSet::new();

    for node in &episode.nodes {
        let Some(new_text) = node.description.as_deref() else {
            continue;
        };
        let Some(entity) = store.lookup(&resolved_node_iri(node, base_ns))? else {
            continue;
        };
        if !reconciled.insert((entity, new_text)) {
            continue;
        }
        // Only a changed description needs the individual owner transactions.
        if !claim_values::values(store, entity, graph, Some(&[comment]))?
            .iter()
            .any(|(_, value)| matches!(value, Value::Str(old) if old != new_text))
        {
            continue;
        }
        let comments = store.attribute_history_in_graph(entity, comment, graph)?;
        let superseded: Vec<_> = comments
            .iter()
            .filter(|fact| {
                fact.op == Op::Assert
                    && fact.valid_to.is_none()
                    && matches!(&fact.value, Value::Str(old) if old != new_text)
            })
            .collect();

        // Each co-owner of a superseded text is an owner like the row's own
        // transaction, so its episode keeps the text too (`claim_owners`).
        let mut owned = Vec::new();
        for old in superseded {
            owned.push((old.tx, old.valid_from.clone(), old));
            for (tx, from) in store.live_co_owners(entity, comment, &old.value, graph)? {
                owned.push((tx, from, old));
            }
        }
        for (tx, valid_from, old) in owned {
            let episode_entity = same_tx_attribution(store, entity, generated_by, graph, tx)?
                .ok_or_else(|| {
                    Error::InvalidValue(format!(
                        "cannot revise description for '{}': the current comment from tx {} has \
                         no same-transaction prov:wasGeneratedBy attribution; refusing to discard \
                         provenance",
                        node.name, tx
                    ))
                })?;

            datums.push(Datum {
                entity,
                attribute: comment,
                value: old.value.clone(),
                valid_from: valid_from.clone(),
                valid_to: None,
                op: Op::Retract,
            });
            datums.push(Datum {
                entity: episode_entity,
                attribute: comment,
                value: old.value.clone(),
                valid_from,
                valid_to: None,
                op: Op::Assert,
            });
        }
    }
    Ok(())
}

/// The first `prov:wasGeneratedBy` reference asserted on `entity` in `graph` in
/// transaction `tx`, in the value order the full-history scan used.
///
/// For a bulk transaction, filter `tx` inside the `(e, a, v, tx)` primary
/// key instead of fetching every historical row through `idx_geav` or walking
/// millions of transaction rows through `idx_tx`. Small transactions use the
/// transaction index below, avoiding even the primary key's attribution scan.
pub(super) const SAME_TX_ATTRIBUTION_SQL: &str =
    "SELECT v FROM facts WHERE e = ?1 AND a = ?2 AND +tx = ?3 AND +g = ?4 AND op = 1 ORDER BY v";

fn same_tx_attribution(
    store: &Store,
    entity: i64,
    generated_by: i64,
    graph: i64,
    tx: i64,
) -> Result<Option<i64>> {
    // Count at most 257 covering-index entries. Ordinary episode transactions
    // have only a few dozen rows, even when the subject has years of history.
    // Do not infer transaction size from source metadata or planner statistics.
    let size: i64 = store.conn.query_row(
        "SELECT COUNT(*) FROM (SELECT 1 FROM facts INDEXED BY idx_tx WHERE tx=?1 LIMIT 257)",
        [tx],
        |row| row.get(0),
    )?;
    let sql = if size <= 256 {
        "SELECT v FROM facts INDEXED BY idx_tx \
         WHERE e=?1 AND a=?2 AND tx=?3 AND g=?4 AND op=1 ORDER BY v"
    } else {
        SAME_TX_ATTRIBUTION_SQL
    };
    let mut stmt = store.conn.prepare_cached(sql)?;
    let mut rows = stmt.query(rusqlite::params![entity, generated_by, tx, graph])?;
    while let Some(row) = rows.next()? {
        let bytes: Vec<u8> = row.get(0)?;
        if let Value::Ref(id) = Value::from_bytes(&bytes)? {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

#[cfg(test)]
#[path = "attribution_tests.rs"]
mod attribution_tests;
