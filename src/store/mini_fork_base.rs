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
/// A mini holds the ACTIVE state of each member at the cut; history stays at
/// home (docs/design/per-agent-seeds-mini-live.md, rule 2).
pub fn member_journal(store: &Store, cut: i64, graph: &str) -> Result<BaseJournal> {
    member_journal_with_budget(store, cut, graph, DEFAULT_BASE_ROW_BUDGET)
}

/// Reconstruct one member, refusing before loading rows above `base_row_budget`.
/// Counts the rows active at the transaction cut, never retracted history.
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
    let mut terms = Terms::new(store);
    for fact in active_member_facts(store, g, cut, base_row_budget)? {
        // Every active row was open at the cut: either it is still open, or
        // its close is a retraction recorded after the cut.
        rows.push(BaseRow {
            triple: terms.triple(&fact)?,
            valid_from: fact.valid_from,
            valid_to: None,
        });
    }
    BaseJournal::from_rendered(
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

/// Renders facts as canonical N-Triples, resolving each term id once, and
/// refuses blank nodes. The output is exactly
/// [`crate::changeset_store::fact_statement`]'s triple; a
/// member of a few million rows repeats the same subjects and predicates many
/// times, and resolving each one per row was most of the cost of a journal.
struct Terms<'a> {
    store: &'a Store,
    cache: std::collections::HashMap<i64, oxrdf::Term>,
}

impl<'a> Terms<'a> {
    fn new(store: &'a Store) -> Self {
        Self {
            store,
            cache: std::collections::HashMap::new(),
        }
    }

    fn term(&mut self, id: i64) -> Result<oxrdf::Term> {
        if let Some(term) = self.cache.get(&id) {
            return Ok(term.clone());
        }
        let term = crate::rdf::value_to_term(self.store, &crate::types::Value::Ref(id))?;
        self.cache.insert(id, term.clone());
        Ok(term)
    }

    fn triple(&mut self, fact: &crate::Fact) -> Result<String> {
        // A blank node refuses exactly as the journal's own check does: a
        // base row must be canonical and skolemized.
        let skolemized =
            || crate::client_changeset::refuse("base row must be canonical and skolemized");
        let oxrdf::Term::NamedNode(subject) = self.term(fact.entity)? else {
            return Err(skolemized());
        };
        let oxrdf::Term::NamedNode(predicate) = self.term(fact.attribute)? else {
            return Err(Error::InvalidValue("bad predicate IRI".into()));
        };
        let object = match &fact.value {
            crate::types::Value::Ref(id) => self.term(*id)?,
            value => crate::rdf::value_to_term(self.store, value)?,
        };
        if matches!(object, oxrdf::Term::BlankNode(_)) {
            return Err(skolemized());
        }
        let quad = oxrdf::Quad::new(subject, predicate, object, oxrdf::GraphName::DefaultGraph);
        Ok(Statement::from_quad(&quad).triple)
    }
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

/// The rows of graph `g` active at `cut`: exactly the merge planner's home
/// base ([`Store::graph_facts_as_of`]: `op = 1`, `tx <= cut` and
/// `valid_to IS NULL OR retracted_tx > cut`), deduplicated on `(e, a, value)`
/// keeping the earliest transaction.
///
/// It never walks a member's history. Rows still open are found through the
/// partial current-fact index and read in table order; rows closed after the cut through the
/// retraction index, which holds only closes and is short when the cut is
/// recent. A row closed at or before the cut, or one written with a bounded
/// interval and never retracted, is history: home answers for it.
/// It refuses as soon as more than `budget` rows are active.
fn active_member_facts(store: &Store, g: i64, cut: i64, budget: usize) -> Result<Vec<crate::Fact>> {
    // The subquery collects the open rows' rowids from the partial index;
    // SQLite sorts that list, so the table is visited in page order rather
    // than at random, which is what makes a cold large home fast.
    const OPEN: &str = "SELECT e, a, v, tx, valid_from FROM facts WHERE rowid IN \
         (SELECT rowid FROM facts INDEXED BY idx_current_g \
          WHERE g = ?1 AND op = 1 AND valid_to IS NULL) \
         AND g = ?1 AND op = 1 AND valid_to IS NULL AND tx <= ?2";
    const CLOSED_LATER: &str = "SELECT e, a, v, tx, valid_from FROM facts \
         INDEXED BY idx_retracted_tx \
         WHERE retracted_tx > ?2 AND retracted_tx IS NOT NULL \
         AND g = ?1 AND op = 1 AND valid_to IS NOT NULL AND tx <= ?2";
    let mut raw: Vec<(i64, i64, i64, Vec<u8>, String)> = Vec::new();
    for sql in [OPEN, CLOSED_LATER] {
        let mut stmt = store.conn.prepare(sql)?;
        let mut rows = stmt.query(rusqlite::params![g, cut])?;
        while let Some(row) = rows.next()? {
            if raw.len() >= budget {
                return Err(invalid(crate::mini_quipu_refusal::InputCause::BaseRowBound));
            }
            raw.push((
                row.get(0)?,
                row.get(1)?,
                row.get(3)?,
                row.get(2)?,
                row.get(4)?,
            ));
        }
    }
    raw.sort_unstable_by_key(|x| (x.0, x.1, x.2));
    let mut seen = std::collections::HashSet::new();
    let mut facts = Vec::with_capacity(raw.len());
    for (e, a, tx, v, valid_from) in raw {
        let value = crate::types::Value::from_bytes(&v)?;
        if seen.insert((e, a, value.term_key())) {
            facts.push(crate::Fact {
                entity: e,
                attribute: a,
                value,
                tx,
                valid_from,
                valid_to: None,
                op: crate::types::Op::Assert,
            });
        }
    }
    Ok(facts)
}

pub(super) fn shapes_hash(store: &Store, cut: i64) -> Result<String> {
    let shapes = shapes_at_cut(store, cut)?.unwrap_or_default();
    Ok(digest(shapes.as_bytes()))
}

pub(super) fn shapes_at_cut(store: &Store, cut: i64) -> Result<Option<String>> {
    if cut == store.latest_tx_id()? {
        store.get_combined_shapes()
    } else {
        store.get_combined_shapes_as_of(&crate::store::AsOf {
            tx: Some(cut),
            valid_at: None,
        })
    }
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
