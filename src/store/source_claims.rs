//! Per-source audit claims and first/last visible fact transitions.
use super::Store;
use crate::{Result, Value};
use rusqlite::params;

#[cfg(test)]
#[path = "claim_window_tests.rs"]
mod claim_window_tests;

/// Physical-claim selector. A window is exclusive at its lower watermark and
/// inclusive at its upper watermark; it never widens to all producer claims.
#[derive(Clone, Copy)]
pub(super) struct ClaimWindow {
    pub after: i64,
    pub through: i64,
}

/// Rechecked after acquiring SQLite's writer reservation. Registry edits need
/// their own comparison: loading an ontology need not advance the fact head.
pub(super) struct WindowGuard {
    pub head: i64,
    pub ontology: (String, String, String),
}

impl Store {
    pub(super) fn check_window_guard(&self, guard: &WindowGuard) -> Result<()> {
        if self.latest_tx_id()? != guard.head || !self.list_ontologies()?.contains(&guard.ontology)
        {
            return Err(crate::Error::InvalidValue(
                "ontology window plan changed; preview again before applying".into(),
            ));
        }
        Ok(())
    }
}

impl Store {
    /// Replace one producer snapshot without widening its retraction scope.
    pub(crate) fn transact_snapshot(
        &mut self,
        datums: &[super::Datum],
        timestamp: &str,
        actor: Option<&str>,
        source: &str,
        graph: i64,
    ) -> Result<i64> {
        self.transact_to_graph_scoped(datums, timestamp, actor, Some(source), graph, Some(source))
    }
}

impl Store {
    pub(crate) fn has_fact_claim(&self, e: i64, a: i64, value: &Value, graph: i64) -> Result<bool> {
        let mut stmt = self.prepare_cached("SELECT 1 FROM facts WHERE e=?1 AND a=?2 AND v=?3 AND g=?4 AND op=1 AND valid_to IS NULL LIMIT 1")?;
        for bytes in self.literal_aliases(value, false)? {
            if stmt.exists(params![e, a, bytes, graph])? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn source_has_fact_claim(
        &self,
        datum: &super::Datum,
        graph: i64,
        source: Option<&str>,
    ) -> Result<bool> {
        let mut stmt = self.prepare_cached("SELECT 1 FROM facts f JOIN transactions t ON t.id=f.tx WHERE f.e=?1 AND f.a=?2 AND f.v=?3 AND f.g=?4 AND f.op=1 AND f.valid_to IS NULL AND t.source IS ?5 LIMIT 1")?;
        for bytes in self.literal_aliases(&datum.value, false)? {
            if stmt.exists(params![
                datum.entity,
                datum.attribute,
                &bytes,
                graph,
                source
            ])? || self.source_has_co_owner(
                datum.entity,
                datum.attribute,
                &bytes,
                graph,
                source,
            )? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Write raw audit rows, returning only changes to logical RDF presence.
    /// A source restriction narrows closures; it never changes lookup identity.
    pub(super) fn stage_source_claims(
        &self,
        datums: &[super::Datum],
        graph: i64,
        tx: i64,
        timestamp: &str,
        retract_source: Option<&str>,
        window: Option<ClaimWindow>,
    ) -> Result<(Vec<super::Datum>, Vec<super::Datum>)> {
        self.stage_source_claims_inner(datums, graph, tx, timestamp, retract_source, window, false)
    }

    /// C1 lifecycle changes close validity, retaining assertion history. The
    /// logical before/after delta still reaches gates, events and observers.
    /// The fact log retains the original assertion with its closed interval.
    pub(super) fn stage_mapping_valid_time(
        &self,
        datums: &[super::Datum],
        graph: i64,
        tx: i64,
        timestamp: &str,
    ) -> Result<(Vec<super::Datum>, Vec<super::Datum>)> {
        self.stage_source_claims_inner(datums, graph, tx, timestamp, None, None, true)
    }

    #[allow(clippy::too_many_arguments)]
    fn stage_source_claims_inner(
        &self,
        datums: &[super::Datum],
        graph: i64,
        tx: i64,
        timestamp: &str,
        retract_source: Option<&str>,
        window: Option<ClaimWindow>,
        valid_time_only: bool,
    ) -> Result<(Vec<super::Datum>, Vec<super::Datum>)> {
        use super::claim_batch::Row;
        use crate::Op;
        let _phase = crate::episode_profile::phase(crate::episode_profile::Phase::Insert);
        let source: Option<String> =
            self.conn
                .query_row("SELECT source FROM transactions WHERE id=?1", [tx], |row| {
                    row.get(0)
                })?;
        let mut before = std::collections::BTreeMap::new();
        let mut pending = super::claim_batch::ClaimBatch::default();

        for datum in datums {
            crate::promotion_control::check()?;
            pending.flush_for(self, datum.entity, datum.attribute)?;
            let present =
                self.has_fact_claim(datum.entity, datum.attribute, &datum.value, graph)?;
            let new_claim = if present && datum.op == Op::Assert {
                !self.source_has_fact_claim(datum, graph, source.as_deref())?
            } else {
                false
            };
            if matches!(datum.op, Op::Assert | Op::Retract) {
                before
                    .entry((datum.entity, datum.attribute, datum.value.term_key()))
                    .or_insert_with(|| (datum.clone(), present));
            }
            if datum.op == Op::Retract {
                let mut close = self.prepare_cached("UPDATE facts SET valid_to=?1,retracted_tx=?6 WHERE e=?2 AND a=?3 AND v=?4 AND g=?5 AND op=1 AND valid_to IS NULL AND (?7 IS NULL OR tx IN (SELECT id FROM transactions WHERE source=?7)) AND (?8 IS NULL OR (tx>?8 AND tx<=?9))")?;
                // Closing writes facts directly; keep the old write order.
                pending.flush(self)?;
                for bytes in self.literal_aliases(&datum.value, false)? {
                    // Co-owners first: their liveness reads the rows closed next.
                    let heir = self.close_co_owners(
                        datum.entity,
                        datum.attribute,
                        &bytes,
                        graph,
                        tx,
                        datum.valid_to.as_deref().unwrap_or(timestamp),
                        retract_source,
                        window,
                    )?;
                    let count = close.execute(params![
                        datum.valid_to.as_deref().unwrap_or(timestamp),
                        datum.entity,
                        datum.attribute,
                        bytes,
                        graph,
                        tx,
                        retract_source,
                        window.map(|w| w.after),
                        window.map(|w| w.through)
                    ])?;
                    // This transaction may itself hold the value now. A row
                    // per value and transaction is all there is, and its claim
                    // comes before the record of the one it closed, which the
                    // closed row still names (`changes_carry.rs`).
                    let held_here = retract_source.is_some()
                        && count > 0
                        && (self.claim_own_slot(
                            datum.entity,
                            datum.attribute,
                            &bytes,
                            graph,
                            tx,
                        )? || self
                            .prepare_cached(
                                "SELECT 1 FROM facts WHERE e=?1 AND a=?2 AND v=?3 AND g=?4 \
                                 AND tx=?5 AND op=1 AND valid_to IS NULL",
                            )?
                            .exists(params![datum.entity, datum.attribute, bytes, graph, tx])?);
                    if count > 0 && !valid_time_only && !held_here {
                        // Exact original blob in the immutable retraction log.
                        pending.push(
                            self,
                            Row {
                                e: datum.entity,
                                a: datum.attribute,
                                v: bytes,
                                g: graph,
                                tx,
                                valid_from: datum.valid_from.clone(),
                                valid_to: datum.valid_to.clone(),
                                op: Op::Retract as i32,
                            },
                        )?;
                    }
                    // A claim of this transaction has its own row by now.
                    if let Some(heir) = heir.filter(|h| count > 0 && h.tx != tx) {
                        self.promote_heir(&heir, tx)?;
                    }
                }
            } else if new_claim
                && !valid_time_only
                && self.record_co_owner(datum, graph, tx, source.as_deref())?
            {
                // An unchanged value under a new episode source: ownership
                // without another current row (`claim_owners`).
            } else if !present || new_claim {
                pending.push(
                    self,
                    Row {
                        e: datum.entity,
                        a: datum.attribute,
                        v: datum.value.to_bytes(),
                        g: graph,
                        tx,
                        valid_from: datum.valid_from.clone(),
                        valid_to: datum.valid_to.clone(),
                        op: datum.op as i32,
                    },
                )?;
            }
        }
        pending.flush(self)?;
        // Consumers see the committed before/after transition, not intermediate
        // disappearances inside a retract/assert batch. The schema has one row
        // per blob/transaction, so repeated operations replace only this tx's
        // staged row. Earlier assertions retain their bytes and closure tx.
        let mut asserts = Vec::new();
        let mut retracts = Vec::new();
        for (_, (mut datum, was_present)) in before {
            let present =
                self.has_fact_claim(datum.entity, datum.attribute, &datum.value, graph)?;
            match (was_present, present) {
                (false, true) => {
                    datum.op = Op::Assert;
                    asserts.push(datum);
                }
                (true, false) => {
                    datum.op = Op::Retract;
                    retracts.push(datum);
                }
                _ => {}
            }
        }
        Ok((asserts, retracts))
    }
}

impl Store {
    /// Project physical claims to RDF statements after applying scope/time/source filters.
    /// History and retraction planners deliberately keep using `collect_facts`.
    pub(crate) fn collect_visible_facts(
        stmt: &mut rusqlite::Statement<'_>,
        params: impl rusqlite::Params,
    ) -> Result<Vec<crate::Fact>> {
        let mut facts = Self::collect_facts(stmt, params)?;
        let mut seen = std::collections::HashSet::new();
        facts.retain(|f| seen.insert((f.entity, f.attribute, f.value.term_key())));
        Ok(facts)
    }
}
