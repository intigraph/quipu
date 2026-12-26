//! A bounded, statement-local snapshot of the composed term aliases.

use std::collections::HashMap;

use super::pattern_util::check_eval_budget;
use super::{Bindings, TemporalContext};
use crate::{Result, Store};
use spargebra::term::{TermPattern, TriplePattern};

pub(super) fn snapshot(store: &Store, ctx: &TemporalContext) -> Result<Option<HashMap<i64, i64>>> {
    // Even a short alias prefix can scan entire disjoint dictionaries.
    if !store.has_attachments() || store.alias_view {
        return Ok(None);
    }
    // The exclusive connection borrow keeps this TEMP table stable during
    // the scan. A large composition keeps canonical_id's indexed lookup;
    // never use an incomplete prefix as an alias map.
    let mut statement =
        store.prepare("SELECT alias_id, canonical_id FROM term_alias LIMIT 4097")?;
    let mut rows = statement.query([])?;
    let mut aliases = HashMap::new();
    while let Some(row) = rows.next()? {
        check_eval_budget(ctx, aliases.len(), 0)?;
        aliases.insert(row.get(0)?, row.get(1)?);
        if aliases.len() > 4096 {
            return Ok(None);
        }
    }
    Ok(Some(aliases))
}

/// Count calls at the dictionary boundary for the grouped right operand.
#[cfg(test)]
pub(crate) mod probes {
    use std::cell::Cell;

    thread_local! {
        pub(crate) static BOUNDS: Cell<Option<(usize, usize)>> = const { Cell::new(None) };
        pub(super) static COUNTS: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
        pub(super) static CAP: Cell<usize> = const { Cell::new(super::MAX_TERMS) };
    }

    pub(crate) fn measure<T>(cap: usize, run: impl FnOnce() -> T) -> (T, (usize, usize)) {
        let prev = CAP.replace(cap);
        COUNTS.set((0, 0));
        let output = run();
        CAP.set(prev);
        (output, COUNTS.get())
    }
}

const MAX_TERMS: usize = 16_384;

/// The aliases known when the store opened, for one scan. The table is a fast
/// path and never proof of absence: main may have learned a layer's IRI since,
/// and the bound values this scan is compared with already use that new id.
struct Snapshot {
    aliases: HashMap<i64, i64>,
    /// Main's own term space. Its ids are canonical and need no lookup.
    local_space: i64,
}

impl Snapshot {
    /// `Some` when the answer needs no dictionary.
    fn known(&self, id: i64) -> Option<i64> {
        if let Some(&canonical) = self.aliases.get(&id) {
            return Some(canonical);
        }
        (id < 0 || id >> crate::schema::SPACE_BITS == self.local_space).then_some(id)
    }
}

/// One grouped scan under the composed read pin. A canonical ID alone is
/// not proof that a variable can bind it. Keep those two lookups separate.
#[derive(Default)]
pub(super) struct Dictionary {
    snapshot: Option<Snapshot>,
    canonical: HashMap<i64, i64>,
    validated: HashMap<i64, i64>,
    cap: usize,
}

impl Dictionary {
    pub(super) fn for_scan(
        store: &Store,
        ctx: &TemporalContext,
        tp: &TriplePattern,
        bindings: &Bindings,
    ) -> Result<Self> {
        let snapshot = match &tp.subject {
            TermPattern::Variable(variable) if !bindings.contains_key(variable.as_str()) => {
                snapshot(store, ctx)?
            }
            _ => None,
        };
        let snapshot = match snapshot {
            Some(aliases) => Some(Snapshot {
                aliases,
                local_space: store.local_term_space()?,
            }),
            None => None,
        };
        let mut scan = Self {
            // The scan's statement pins one read snapshot, so an answer holds
            // for all of its rows.
            cap: if snapshot.is_some() { MAX_TERMS } else { 0 },
            snapshot,
            ..Self::default()
        };
        if store.alias_view && super::limited_scan::grouped_right() {
            scan.cap = MAX_TERMS;
            #[cfg(test)]
            {
                scan.cap = probes::CAP.get();
            }
        }
        Ok(scan)
    }

    pub(super) fn canonical(&mut self, store: &Store, id: i64) -> Result<i64> {
        if let Some(known) = self.snapshot.as_ref().and_then(|s| s.known(id)) {
            return Ok(known);
        }
        if self.cap > 0
            && let Some(&canonical) = self.canonical.get(&id)
        {
            return Ok(canonical);
        }
        if self.snapshot.is_some() {
            let current = store.current_canonical(id)?;
            let canonical = current.unwrap_or(id);
            if self.canonical.len() < self.cap {
                self.canonical.insert(id, canonical);
                // A dictionary row proved this id, so binding it needs no
                // second lookup. An id no file holds still fails there.
                if current.is_some() && self.validated.len() < self.cap {
                    self.validated.insert(canonical, canonical);
                }
            }
            return Ok(canonical);
        }
        #[cfg(test)]
        if super::limited_scan::grouped_right() {
            let (c, r) = probes::COUNTS.get();
            probes::COUNTS.set((c + 1, r));
        }
        let canonical = store.canonical_id(id)?;
        if self.canonical.len() < self.cap {
            self.canonical.insert(id, canonical);
        }
        Ok(canonical)
    }

    pub(super) fn reference(&mut self, store: &Store, id: i64) -> Result<crate::Value> {
        if self.cap > 0
            && let Some(&validated) = self.validated.get(&id)
        {
            return Ok(crate::Value::Ref(validated));
        }
        #[cfg(test)]
        if super::limited_scan::grouped_right() {
            let (c, r) = probes::COUNTS.get();
            probes::COUNTS.set((c, r + 1));
        }
        let iri = store.resolve(id)?;
        let validated = store.lookup(&iri)?.unwrap_or(id);
        if self.validated.len() < self.cap {
            self.validated.insert(id, validated);
        }
        Ok(crate::Value::Ref(validated))
    }
}

#[cfg(test)]
#[test]
fn unresolved_reference_is_never_cached() {
    let store = Store::open_in_memory().unwrap();
    let mut dictionary = Dictionary {
        cap: 1,
        ..Dictionary::default()
    };
    for _ in 0..2 {
        assert!(dictionary.reference(&store, i64::MAX).is_err());
        assert!(dictionary.validated.is_empty());
    }
}
