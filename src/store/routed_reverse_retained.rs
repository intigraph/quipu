//! One retained member of a graph set, read once and proven unchanged since.
use super::sides::Sides;
use super::*;
use crate::store::set_lifecycle::{
    compare::{Difference, compare},
    digest::sorted_digest,
    proof::Watch,
};

/// Legacy still holds the member as the forward fence sealed it, and the
/// owner holds the state to bring back. Both are read in full once. Later
/// checks repeat that read only when a change counter of a file moved by more
/// than the bookkeeping rows of the reverse itself; none is ever skipped.
pub(in crate::store) struct SetMember<'a> {
    graph: &'a str,
    sealed: &'a str,
    owner: &'a Store,
    owner_watch: Watch,
    legacy_watch: Option<Watch>,
    owner_digest: String,
    owner_facts: usize,
    legacy_digest: String,
    /// `None` once it was applied or the files moved on.
    difference: Option<Difference>,
    /// Full reads of this member so far, in the legacy file and in the owner.
    pub(in crate::store) reads: [usize; 2],
}

impl<'a> SetMember<'a> {
    /// Read both files at the same time, in bounded memory.
    pub(in crate::store) fn read(
        legacy: &mut Store,
        owner: &'a Store,
        graph: &'a str,
        sealed: &'a str,
    ) -> Result<Self> {
        // Before the reads that they protect.
        let (owner_watch, legacy_watch) = (Watch::start(owner)?, Watch::start(legacy)?);
        let found = compare(legacy, owner, graph)?;
        Ok(Self {
            graph,
            sealed,
            owner,
            owner_watch,
            legacy_watch: Some(legacy_watch),
            owner_digest: found.owner,
            owner_facts: found.owner_facts,
            legacy_digest: found.legacy,
            difference: Some(found.difference),
            reads: [1, 1],
        })
    }

    /// Seal and size of the owner member as last read.
    pub(in crate::store) fn owner_seal(&self) -> (&str, usize) {
        (&self.owner_digest, self.owner_facts)
    }

    /// The owner is held exclusively during an execution, so a second read is
    /// for a preview only: any commit there changes what would be reversed.
    fn check_owner(&mut self) -> Result<()> {
        if !self.owner_watch.holds(self.owner)? {
            self.reads[1] += 1;
            let watch = Watch::start(self.owner)?;
            if self.owner.member_current_digest(self.graph)? != self.owner_digest {
                return Err(refused("the owner member changed during the reverse"));
            }
            self.owner_watch = watch;
        }
        Ok(())
    }

    fn legacy_digest(&mut self, legacy: &Store) -> Result<&str> {
        if let Some(watch) = self.legacy_watch
            && watch.holds(legacy)?
        {
            return Ok(&self.legacy_digest);
        }
        self.reads[0] += 1;
        let watch = Watch::start(legacy)?;
        let g = legacy.committed_graph_id(self.graph)?;
        let digest = sorted_digest(legacy, self.graph, g)?;
        if digest != self.legacy_digest {
            self.legacy_digest = digest;
            self.difference = None;
        }
        self.legacy_watch = Some(watch);
        Ok(&self.legacy_digest)
    }
}

impl Sides for SetMember<'_> {
    fn owner(&mut self, _: &Store) -> Result<(String, usize)> {
        self.check_owner()?;
        Ok((
            format!("current/v1:{}", self.owner_digest),
            self.owner_facts,
        ))
    }

    fn refuse_drift(&mut self, legacy: &Store, _: ReverseState) -> Result<()> {
        let sealed = self.sealed;
        if self.legacy_digest(legacy)? != sealed {
            return Err(Error::GraphSetFenceBreach {
                graph: self.graph.into(),
            });
        }
        Ok(())
    }

    fn reconcile(&mut self, legacy: &mut Store, g: i64, at: &str) -> Result<()> {
        // Taken right after a check that legacy still holds the compared state.
        let difference = self
            .difference
            .take()
            .ok_or_else(|| refused("the legacy member changed after it was compared"))?;
        let removed = legacy.facts_at(g, &difference.legacy)?;
        let owner_graph = self.owner.routed_graph_id(self.graph)?;
        let added = self.owner.facts_at(owner_graph, &difference.owner)?;
        legacy.apply_difference(g, &removed, &added, at)
    }

    fn equal(&mut self, legacy: &Store) -> Result<bool> {
        self.check_owner()?;
        self.legacy_digest(legacy)?;
        Ok(self.legacy_digest == self.owner_digest)
    }

    fn wrote(&mut self, legacy: &Store, before: u64, rows: u64) {
        if let Some(watch) = &mut self.legacy_watch {
            watch.account(legacy, before, rows);
        }
    }
}

impl Store {
    pub(in crate::store) fn retained_reverse_state(
        &self,
        plan: &ReversePlan<'_>,
        member: &mut SetMember<'_>,
    ) -> Result<ReverseState> {
        let state = self.reverse_state_of(plan, member)?.0;
        if state == ReverseState::Reconciling {
            member.refuse_drift(self, state)?;
        }
        Ok(state)
    }

    pub(in crate::store) fn retained_reverse_step(
        &mut self,
        plan: &ReversePlan<'_>,
        member: &mut SetMember<'_>,
        at: &str,
    ) -> Result<ReverseState> {
        // SQLite counts writes even when COMMIT or RELEASE rolls them back.
        // A digest read inside the failed step may describe discarded facts.
        self.reverse_step_of(plan, member, at)
            .inspect_err(|_| member.legacy_watch = None)
    }

    /// The legacy member equals the owner member, both as they are now.
    pub(in crate::store) fn retained_reverse_equal(
        &self,
        member: &mut SetMember<'_>,
    ) -> Result<bool> {
        member.equal(self)
    }

    /// The current facts in these rows, in the order of a full export.
    pub(in crate::store) fn facts_at(&self, g: i64, rows: &[i64]) -> Result<Vec<GraphFact>> {
        const SQL: &str = "SELECT f.e, f.a, f.v, f.valid_from, t.source \
             FROM facts f JOIN transactions t ON f.tx = t.id \
             WHERE f.rowid = ?1 AND +f.g = ?2 AND f.op = 1 AND f.valid_to IS NULL";
        let mut found = Vec::with_capacity(rows.len());
        for row in rows {
            self.each_graph_row(SQL, [row, &g], |r, fact| {
                let key: (i64, i64, Vec<u8>) = (r.get(0)?, r.get(1)?, r.get(2)?);
                found.push((key, fact));
                Ok(())
            })?;
        }
        if found.len() != rows.len() {
            return Err(refused("a compared fact is no longer current"));
        }
        found.sort_by(|(a, x), (b, y)| {
            (a, &x.fact.valid_from, &x.source).cmp(&(b, &y.fact.valid_from, &y.source))
        });
        Ok(found.into_iter().map(|(_, fact)| fact).collect())
    }
}
