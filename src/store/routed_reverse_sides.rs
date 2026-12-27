//! What a reverse step has to know about the two files, and the import.
use super::*;
use crate::Op;
use crate::store::{Datum, source_claims::ClaimWindow};
use std::collections::{HashMap, VecDeque};

/// The owner's facts and the legacy graph of one reverse. Every answer is
/// about the files as they are when it is given, not as they once were read.
pub(super) trait Sides {
    /// The owner's whole-graph digest, as journaled, and its fact count.
    fn owner(&mut self, legacy: &Store) -> Result<(String, usize)>;
    /// Refuse when the legacy graph is not what the fence left there.
    fn refuse_drift(&mut self, legacy: &Store, state: ReverseState) -> Result<()>;
    /// Make the legacy graph hold exactly the owner's facts.
    fn reconcile(&mut self, legacy: &mut Store, g: i64, at: &str) -> Result<()>;
    /// Whether the legacy graph holds exactly the owner's facts.
    fn equal(&mut self, legacy: &Store) -> Result<bool>;
    /// Account for a bookkeeping write that began at `before` total changes
    /// and may have written `rows` rows.
    fn wrote(&mut self, _legacy: &Store, _before: u64, _rows: u64) {}
}

/// Run a write that touches at most `rows` ledger rows and no fact.
pub(super) fn ledger(
    sides: &mut impl Sides,
    legacy: &Store,
    rows: u64,
    write: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let before = legacy.conn.total_changes();
    write()?;
    sides.wrote(legacy, before, rows);
    Ok(())
}

/// One graph whose owner facts the caller exported into memory.
pub(super) struct Exported<'a> {
    graph: &'a str,
    facts: &'a [GraphFact],
    sha: String,
}

impl<'a> Exported<'a> {
    pub(super) fn new(graph: &'a str, facts: &'a [GraphFact]) -> Self {
        Self {
            graph,
            facts,
            sha: graph_multiset_sha256(graph, facts),
        }
    }
}

impl Sides for Exported<'_> {
    fn owner(&mut self, _: &Store) -> Result<(String, usize)> {
        Ok((self.sha.clone(), self.facts.len()))
    }

    fn refuse_drift(&mut self, legacy: &Store, state: ReverseState) -> Result<()> {
        if state == ReverseState::Planned && !legacy.legacy_graph_facts(self.graph)?.is_empty() {
            return Err(refused("the legacy graph already holds current facts"));
        }
        Ok(())
    }

    fn reconcile(&mut self, legacy: &mut Store, g: i64, at: &str) -> Result<()> {
        let held = legacy.graph_facts(g)?;
        let (removed, added) = difference(&held, self.facts);
        legacy.apply_difference(g, removed, added, at)
    }

    fn equal(&mut self, legacy: &Store) -> Result<bool> {
        let held = legacy.legacy_graph_facts(self.graph)?;
        Ok(graph_multiset_sha256(self.graph, &held) == self.sha)
    }
}

/// The facts only `old` holds and the facts only `new` holds, multiplicity
/// included, each in its own order. One lookup per fact.
pub(super) fn difference<'f>(
    old: &'f [GraphFact],
    new: &'f [GraphFact],
) -> (Vec<&'f GraphFact>, Vec<&'f GraphFact>) {
    let mut places: HashMap<String, VecDeque<usize>> = HashMap::with_capacity(new.len());
    for (place, fact) in new.iter().enumerate() {
        places.entry(exact_key(fact)).or_default().push_back(place);
    }
    let mut kept = vec![false; new.len()];
    let removed = old
        .iter()
        .filter(|fact| {
            let same = places.get_mut(&exact_key(fact));
            match same.and_then(VecDeque::pop_front) {
                Some(place) => {
                    kept[place] = true;
                    false
                }
                None => true,
            }
        })
        .collect();
    let added = new.iter().zip(&kept).filter(|(_, kept)| !**kept);
    (removed, added.map(|(fact, _)| fact).collect())
}

/// Exact native bytes, including NaN payloads. Semantic literal equality
/// cannot identify a retained physical claim.
fn exact_key(f: &GraphFact) -> String {
    format!(
        "{:?}",
        (
            f.source.as_deref(),
            &f.fact.subject,
            &f.fact.predicate,
            f.fact
                .object
                .as_ref()
                .map(String::as_str)
                .map_err(Value::to_bytes),
            &f.fact.valid_from
        )
    )
}

impl Store {
    fn reverse_datum(&self, fact: &GraphFact, op: Op) -> Result<Datum> {
        Ok(Datum {
            entity: self.intern(&fact.fact.subject)?,
            attribute: self.intern(&fact.fact.predicate)?,
            value: match &fact.fact.object {
                Ok(iri) => Value::Ref(self.intern(iri)?),
                Err(value) => value.clone(),
            },
            valid_from: fact.fact.valid_from.clone(),
            valid_to: None,
            op,
        })
    }

    /// Close the claims that the owner no longer holds and assert its new
    /// ones, as ordinary journaled transactions: history stays.
    pub(super) fn apply_difference<'f>(
        &mut self,
        g: i64,
        removed: impl IntoIterator<Item = &'f GraphFact>,
        added: impl IntoIterator<Item = &'f GraphFact>,
        at: &str,
    ) -> Result<()> {
        for old in removed {
            let datum = self.reverse_datum(old, Op::Retract)?;
            let tx: i64 = self.conn.query_row(
                "SELECT f.tx FROM facts f JOIN transactions t ON t.id=f.tx
                 WHERE f.g=?1 AND f.e=?2 AND f.a=?3 AND f.v=?4 AND f.valid_from=?5
                 AND t.source IS ?6 AND f.op=1 AND f.valid_to IS NULL ORDER BY f.tx LIMIT 1",
                params![
                    g,
                    datum.entity,
                    datum.attribute,
                    datum.value.to_bytes(),
                    datum.valid_from,
                    old.source
                ],
                |r| r.get(0),
            )?;
            self.transact_to_graph_window_checked(
                &[datum],
                at,
                None,
                Some("graph-set reverse retraction"),
                g,
                old.source.as_deref(),
                &[],
                None,
                Some(ClaimWindow {
                    after: tx - 1,
                    through: tx,
                }),
                None,
            )?;
        }
        // Separate transactions preserve multiple claims and original valid
        // times, including two producers asserting the same triple.
        for fact in added {
            let datum = self.reverse_datum(fact, Op::Assert)?;
            self.transact_to_graph_scoped(
                &[datum],
                at,
                None,
                fact.source.as_deref(),
                g,
                fact.source.as_deref(),
            )?;
        }
        Ok(())
    }
}
