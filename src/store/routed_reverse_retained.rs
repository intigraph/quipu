//! Retained-state reverse: exact difference through normal transactions.
use super::*;
use crate::types::Op;

impl Store {
    pub(super) fn check_retained_cut(&self, graph: &str, sealed: Option<&str>) -> Result<()> {
        let facts = self.legacy_graph_facts(graph)?;
        if let Some(expected) = sealed {
            let actual = graph_multiset_sha256(graph, &facts);
            if actual != expected {
                return Err(Error::GraphSetFenceBreach {
                    graph: graph.into(),
                    expected: expected.into(),
                    actual,
                });
            }
        } else if !facts.is_empty() {
            return Err(refused("the legacy graph already holds current facts"));
        }
        Ok(())
    }

    fn reconcile_current(
        &mut self,
        graph: &str,
        g: i64,
        owner: &[GraphFact],
        at: &str,
        sealed: Option<&str>,
    ) -> Result<()> {
        // Recheck under the write savepoint, before removing any claims.
        self.check_retained_cut(graph, sealed)?;
        let legacy = self.graph_facts(g)?;
        // Retraction closes all matching claims for a triple. Reassert
        // its desired claims as one group, preserving exact valid times.
        let key = |f: &GraphFact| {
            let mut f = f.clone();
            f.fact.valid_from.clear();
            f.source = None;
            f.canonical(graph)
        };
        let mut old: BTreeMap<String, Vec<&GraphFact>> = BTreeMap::new();
        let mut new: BTreeMap<String, Vec<&GraphFact>> = BTreeMap::new();
        for f in &legacy {
            old.entry(key(f)).or_default().push(f);
        }
        for f in owner {
            new.entry(key(f)).or_default().push(f);
        }
        let mut retract = BTreeMap::new();
        let mut assert = BTreeMap::new();
        let keys: std::collections::BTreeSet<_> = old.keys().chain(new.keys()).collect();
        for k in keys {
            let before = old.get(k).cloned().unwrap_or_default();
            let after = new.get(k).cloned().unwrap_or_default();
            let digest = |rows: &[&GraphFact]| {
                graph_multiset_sha256(
                    graph,
                    &rows.iter().map(|f| (*f).clone()).collect::<Vec<_>>(),
                )
            };
            if digest(&before) == digest(&after) {
                continue;
            }
            if let Some(f) = before.first() {
                retract.entry(None).or_insert_with(Vec::new).push(*f);
            }
            for f in after {
                assert
                    .entry(f.source.as_deref())
                    .or_insert_with(Vec::new)
                    .push(f);
            }
        }
        for (op, groups) in [(Op::Retract, retract), (Op::Assert, assert)] {
            for (source, facts) in groups {
                let mut datums = Vec::new();
                for f in facts {
                    datums.push(super::super::Datum {
                        entity: self.intern(&f.fact.subject)?,
                        attribute: self.intern(&f.fact.predicate)?,
                        value: match &f.fact.object {
                            Ok(iri) => Value::Ref(self.intern(iri)?),
                            Err(v) => v.clone(),
                        },
                        valid_from: f.fact.valid_from.clone(),
                        valid_to: None,
                        op,
                    });
                }
                self.transact_to_graph_scoped(&datums, at, None, source, g, source)?;
            }
        }
        Ok(())
    }

    /// Step 3, inside the caller's savepoint. The fence rows are removed only
    /// for the length of this savepoint; SQLite's single writer means no
    /// other connection can write while they are absent.
    pub(super) fn import_and_prove(
        &mut self,
        graph: &str,
        owner: &[GraphFact],
        at: &str,
        to_r: i64,
        to_g: i64,
        sealed: Option<&str>,
    ) -> Result<()> {
        let boundary_start = self.latest_tx_id()? + 1;
        let held = self.take_fence_rows(graph)?;
        // Recorded creation, so no later open has creator provenance to backfill
        // (a backfill would be a write to a fenced graph).
        self.graph_create_recorded(graph, at, Some("quipu pilot reverse"))?;
        let g = self
            .committed_graph_id(graph)?
            .ok_or_else(|| refused("legacy graph registration failed"))?;
        self.reconcile_current(graph, g, owner, at, sealed)?;
        if graph_multiset_sha256(graph, &self.graph_facts(g)?)
            != graph_multiset_sha256(graph, owner)
        {
            return Err(refused(
                "imported legacy graph differs from the owner; staying Reconciling",
            ));
        }
        self.restore_fence_rows(&held, to_r, to_g)?;
        self.record_member_migration_boundary(graph, boundary_start, to_g, "routed_reverse", at)?;
        self.conn.execute(
            &format!("UPDATE {JOURNAL} SET state = 'proven' WHERE iri = ?1"),
            [graph],
        )?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "routed_reverse_retained_tests.rs"]
mod tests;
