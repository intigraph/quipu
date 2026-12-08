//! Base journal and digest for a mini-Quipu fork registry entry (M1).
//! Reuses the local-sync `BaseJournal` rows and `base_slice_hash` form.
use super::invalid;
use crate::{
    Error, Result, Store,
    changeset::Statement,
    client_changeset::{BaseJournal, BaseRow, digest},
    schema::ROOT_GRAPH_IRI,
};

/// Default maximum number of transaction-visible rows in each mini member.
pub const DEFAULT_BASE_ROW_BUDGET: usize = 10_000;

pub(crate) fn default_base_row_budget() -> usize {
    DEFAULT_BASE_ROW_BUDGET
}

/// One member's frozen base at `cut`, in the local-sync journal form.
/// Bounded intervals that were already bounded at the cut refuse rather than
/// being flattened, exactly as the master base journal does.
pub fn member_journal(store: &Store, cut: i64, graph: &str) -> Result<BaseJournal> {
    member_journal_with_budget(store, cut, graph, DEFAULT_BASE_ROW_BUDGET)
}

/// Reconstruct one member, refusing before loading rows above `base_row_budget`.
/// Counts asserted rows visible at the transaction cut, not retracted history.
pub fn member_journal_with_budget(
    store: &Store,
    cut: i64,
    graph: &str,
    base_row_budget: usize,
) -> Result<BaseJournal> {
    let g = if graph == ROOT_GRAPH_IRI {
        0
    } else {
        store
            .committed_graph_id(graph)?
            .ok_or_else(|| invalid(crate::mini_quipu_refusal::InputCause::HomeMemberAbsent))?
    };
    let mut rows = Vec::new();
    for (fact, retracted_tx) in visible_member_facts(store, g, cut, base_row_budget)? {
        // A bounded interval is admitted only when it was still open at the
        // cut and closed later: that close is this very row's retraction.
        if fact.valid_to.is_some() && retracted_tx.is_none() {
            return Err(invalid(
                crate::mini_quipu_refusal::InputCause::BoundedIntervals,
            ));
        }
        rows.push(BaseRow {
            triple: crate::changeset_store::fact_statement(store, &fact, None)?.triple,
            valid_from: fact.valid_from,
            valid_to: None,
        });
    }
    BaseJournal::new(
        store.store_id()?,
        store.log_epoch()?,
        cut,
        if graph == ROOT_GRAPH_IRI {
            "ROOT"
        } else {
            graph
        }
        .into(),
        shapes_hash(store, cut)?,
        rows,
    )
}

/// Member journals already built during one materialization, reused by its
/// later steps instead of reading the home rows again. A journal is a pure
/// function of the home lineage, epoch, cut, graph and budget (history at or
/// before a cut is immutable), so a hit returns exactly what a rebuild would.
/// Preflight fills it; `record` reuses it when its cut has not moved; `fill`
/// copies from it.
#[derive(Default)]
pub(crate) struct JournalCache {
    key: std::cell::RefCell<Option<(String, String, i64, usize)>>,
    journals: std::cell::RefCell<std::collections::HashMap<String, std::rc::Rc<BaseJournal>>>,
}

impl JournalCache {
    /// The journal of `graph` at `cut`, built once per key.
    pub(crate) fn journal(
        &self,
        store: &Store,
        cut: i64,
        graph: &str,
        base_row_budget: usize,
    ) -> Result<std::rc::Rc<BaseJournal>> {
        let key = (store.store_id()?, store.log_epoch()?, cut, base_row_budget);
        if self.key.borrow().as_ref() != Some(&key) {
            self.journals.borrow_mut().clear();
            *self.key.borrow_mut() = Some(key);
        }
        if let Some(journal) = self.journals.borrow().get(graph) {
            return Ok(journal.clone());
        }
        let journal = std::rc::Rc::new(member_journal_with_budget(
            store,
            cut,
            graph,
            base_row_budget,
        )?);
        self.journals
            .borrow_mut()
            .insert(graph.to_owned(), journal.clone());
        Ok(journal)
    }
}

/// The asserted rows of graph `g` visible at `cut` with their retraction tx:
/// exactly [`Store::facts_as_of_in_graph`] at a tx cut (same predicate, same
/// order, same `(e, a, value)` dedup keeping the first row), read in ONE pass.
/// It refuses as soon as more than `budget` rows are visible, the bound that
/// [`Store::fact_count_as_of`] used to check in a separate pass over the same
/// history. On a large home that history walk is the dominant cost.
fn visible_member_facts(
    store: &Store,
    g: i64,
    cut: i64,
    budget: usize,
) -> Result<Vec<(crate::Fact, Option<i64>)>> {
    let mut stmt = store.conn.prepare(
        "SELECT e, a, v, tx, valid_from, valid_to, retracted_tx FROM facts \
         WHERE op = 1 AND g = ?1 AND tx <= ?2 \
         AND (retracted_tx IS NULL OR retracted_tx > ?2) ORDER BY e, a",
    )?;
    let mut rows = stmt.query(rusqlite::params![g, cut])?;
    let (mut visible, mut seen, mut facts) = (0usize, std::collections::HashSet::new(), Vec::new());
    while let Some(row) = rows.next()? {
        visible += 1;
        if visible > budget {
            return Err(invalid(crate::mini_quipu_refusal::InputCause::BaseRowBound));
        }
        let value = crate::types::Value::from_bytes(&row.get::<_, Vec<u8>>(2)?)?;
        let (e, a): (i64, i64) = (row.get(0)?, row.get(1)?);
        if seen.insert((e, a, value.term_key())) {
            let fact = crate::Fact {
                entity: e,
                attribute: a,
                value,
                tx: row.get(3)?,
                valid_from: row.get(4)?,
                valid_to: row.get(5)?,
                op: crate::types::Op::Assert,
            };
            facts.push((fact, row.get::<_, Option<i64>>(6)?));
        }
    }
    Ok(facts)
}

pub(super) fn shapes_hash(store: &Store, cut: i64) -> Result<String> {
    let shapes = store
        .get_combined_shapes_as_of(&crate::store::AsOf {
            tx: Some(cut),
            valid_at: None,
        })?
        .unwrap_or_default();
    Ok(digest(shapes.as_bytes()))
}

/// The local-sync `base_slice_hash` construction over a set of journals:
/// each canonical N-Quad line paired with its valid interval, sorted, then
/// JSON-encoded and hashed. For one journal this equals its `slice_hash`.
pub fn base_digest<J: std::borrow::Borrow<BaseJournal>>(journals: &[J]) -> Result<String> {
    let mut lines = Vec::new();
    for journal in journals {
        let journal = journal.borrow();
        let graph = (journal.graph() != "ROOT").then(|| journal.graph().to_owned());
        for row in journal.rows() {
            lines.push((
                format!("{} .", Statement::new(&row.triple, graph.clone()).nquad()),
                &row.valid_from,
                &row.valid_to,
            ));
        }
    }
    lines.sort();
    Ok(digest(
        &serde_json::to_vec(&lines).map_err(|e| Error::Serialization(e.to_string()))?,
    ))
}

/// Digest of a store's LIVE writable members as of `cut`: exactly the rows
/// the merge planner reads as a base (`graph_facts_as_of`), in the journal
/// line form of [`base_digest`]. A later merge back plans against the
/// mini-Quipu's own state at the merged head; home records this digest at
/// merge time, and a rewritten or compacted history fails it.
pub fn live_digest(store: &Store, cut: i64, writable: &[String]) -> Result<String> {
    live_digest_with_budget(store, cut, writable, DEFAULT_BASE_ROW_BUDGET)
}

/// Live digest with an explicit per-member row bound.
pub fn live_digest_with_budget(
    store: &Store,
    cut: i64,
    writable: &[String],
    base_row_budget: usize,
) -> Result<String> {
    let mut journals = Vec::new();
    for graph in writable {
        let g = if graph == ROOT_GRAPH_IRI {
            0
        } else {
            store
                .committed_graph_id(graph)?
                .ok_or_else(|| invalid(crate::mini_quipu_refusal::InputCause::MemberAbsent))?
        };
        let facts = store.graph_facts_as_of(g, cut)?;
        if facts.len() > base_row_budget {
            return Err(invalid(crate::mini_quipu_refusal::InputCause::BaseRowBound));
        }
        let rows = facts
            .iter()
            .map(|fact| {
                Ok(BaseRow {
                    triple: crate::changeset_store::fact_statement(store, fact, None)?.triple,
                    valid_from: fact.valid_from.clone(),
                    valid_to: None,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        journals.push(BaseJournal::new(
            store.store_id()?,
            store.log_epoch()?,
            cut,
            if graph == ROOT_GRAPH_IRI {
                "ROOT"
            } else {
                graph
            }
            .into(),
            shapes_hash(store, cut)?,
            rows,
        )?);
    }
    base_digest(&journals)
}

#[cfg(test)]
#[path = "mini_fork_budget_tests.rs"]
mod budget_tests;
