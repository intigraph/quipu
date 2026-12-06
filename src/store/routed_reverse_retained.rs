//! Exact retained-state differences use ordinary journaled transactions.
use super::*;
use crate::Op;
use crate::store::{Datum, source_claims::ClaimWindow};

pub(super) fn check_retained(
    store: &Store,
    graph: &str,
    facts: &[GraphFact],
    sealed: &str,
) -> Result<()> {
    #[cfg(not(unix))]
    {
        let _ = (store, graph, facts, sealed);
        return Err(refused("retained-state reverse requires Unix"));
    }
    #[cfg(unix)]
    if store.member_current_digest_of(graph, facts)? != sealed {
        return Err(Error::GraphSetFenceBreach {
            graph: graph.into(),
        });
    }
    Ok(())
}

impl Store {
    pub(in crate::store) fn retained_reverse_state(
        &self,
        plan: &ReversePlan<'_>,
        owner: &[GraphFact],
        sealed: &str,
    ) -> Result<ReverseState> {
        let state = self.reverse_state_retained(plan, owner, Some(sealed))?.0;
        if state == ReverseState::Reconciling {
            check_retained(
                self,
                plan.graph,
                &self.legacy_graph_facts(plan.graph)?,
                sealed,
            )?;
        }
        Ok(state)
    }

    pub(in crate::store) fn retained_reverse_step(
        &mut self,
        plan: &ReversePlan<'_>,
        owner: &[GraphFact],
        sealed: &str,
        at: &str,
    ) -> Result<ReverseState> {
        self.reverse_step_retained(plan, owner, at, Some(sealed))
    }

    pub(super) fn reverse_digest(
        &self,
        graph: &str,
        facts: &[GraphFact],
        retained: bool,
    ) -> Result<String> {
        #[cfg(unix)]
        if retained {
            return Ok(format!(
                "current/v1:{}",
                self.member_current_digest_of(graph, facts)?
            ));
        }
        let _ = retained;
        Ok(graph_multiset_sha256(graph, facts))
    }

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

    pub(super) fn reconcile_current(
        &mut self,
        graph: &str,
        g: i64,
        owner: &[GraphFact],
        at: &str,
    ) -> Result<()> {
        let legacy = self.legacy_graph_facts(graph)?;
        let mut remaining = owner.to_vec();
        let mut removed = Vec::new();
        for old in legacy {
            // Compare exact native bytes, including NaN payloads. Semantic
            // literal equality cannot identify a retained physical claim.
            if let Some(i) = remaining
                .iter()
                .position(|f| exact_key(f) == exact_key(&old))
            {
                remaining.remove(i);
            } else {
                removed.push(old);
            }
        }
        for old in removed {
            let datum = self.reverse_datum(&old, Op::Retract)?;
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
        for fact in remaining {
            let datum = self.reverse_datum(&fact, Op::Assert)?;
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
