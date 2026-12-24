//! Put a changed set of stored rules in force on a serving store: swap them
//! into the reactive reasoner, then settle the facts already there.
//!
//! The swap shares the writer turn that stored the rules. The settlement does
//! not: it evaluates on a pooled reader and takes the writer lock once per
//! batch (see [`quipu::reasoner::settle`]), because a rule over a large
//! predicate would otherwise stop every other writer until it is done. The
//! request waits for it, so its answer can say what was derived.

use std::sync::Arc;

use quipu::reasoner::settle::{RuleChange, Settled, StoreAccess, settle};
use quipu::reasoner::{Rejected, RuleSet};
use serde_json::{Value as JsonValue, json};

use super::{AppError, SharedStore};

/// The serving store as a settlement uses it.
struct Serving<'a> {
    store: &'a SharedStore,
    /// The rules in force where no reactive reasoner holds them.
    stored: Arc<RuleSet>,
}

impl Serving<'_> {
    fn rules(&self) -> Arc<RuleSet> {
        #[cfg(feature = "reactive-reasoner")]
        if let Some(reasoner) = &self.store.reasoner {
            return reasoner.rules();
        }
        self.stored.clone()
    }
}

impl StoreAccess for Serving<'_> {
    fn read<T>(&mut self, f: impl FnOnce(&quipu::Store) -> T) -> T {
        f(&self.store.read())
    }

    fn write<T>(&mut self, f: impl FnOnce(&mut quipu::Store, &RuleSet) -> T) -> T {
        let (out, work) = {
            let mut st = self.store.lock();
            // Read under the lock: a swap needs it too, so these stay the
            // rules in force for the whole turn.
            let rules = self.rules();
            let out = f(&mut st, &rules);
            (out, st.take_deferred_embed())
        };
        if let Some(work) = work
            && super::super::tools::finish_deferred_embed(self.store, &work).is_err()
        {
            eprintln!("derived facts were written, but embedding them failed");
        }
        out
    }
}

pub(super) fn rejected_json(rejected: &[Rejected]) -> JsonValue {
    rejected.iter().map(Rejected::to_json).collect()
}

fn settled_json(settled: &Settled) -> JsonValue {
    let unfinished: Vec<_> = settled
        .unfinished
        .iter()
        .map(|(graph, error)| json!({"graph": graph, "error": error}))
        .collect();
    json!({
        "asserted": settled.asserted,
        "retracted": settled.retracted,
        "unfinished": unfinished,
    })
}

/// `POST /reason {"withdraw": [...]}`.
pub(super) fn withdraw(
    s: &SharedStore,
    input: &JsonValue,
    ids: &JsonValue,
) -> Result<JsonValue, AppError> {
    let invalid = |message: &str| quipu::Error::InvalidValue(message.into());
    if ["rules", "prefix", "graph", "timestamp"]
        .iter()
        .any(|field| input.get(field).is_some())
    {
        return Err(invalid("`withdraw` cannot be combined with another field").into());
    }
    let ids = ids
        .as_array()
        .and_then(|ids| {
            ids.iter()
                .map(|id| id.as_str().map(str::to_owned))
                .collect::<Option<Vec<_>>>()
        })
        .filter(|ids| !ids.is_empty())
        .ok_or_else(|| invalid("`withdraw` must be a list of rule ids"))?;
    let (change, stored) = {
        let st = s.lock();
        let checked = st.stored_rules().map_err(quipu::Error::from)?;
        if let Some(bad) = checked.rejected.iter().find(|bad| ids.contains(&bad.id)) {
            return Err(invalid(&format!(
                "rule {:?} is still stored; remove it through /shapes first",
                bad.id
            ))
            .into());
        }
        let stored = Arc::new(checked.ruleset.clone());
        (RuleChange::withdrawing(&st, checked.ruleset, &ids)?, stored)
    };
    let settled = settle(&mut Serving { store: s, stored }, &change)?;
    Ok(settled_json(&settled))
}

#[cfg(feature = "reactive-reasoner")]
pub(crate) use reactive::{finish, register_reasoner, resume, swap};

#[cfg(feature = "reactive-reasoner")]
mod reactive {
    use super::*;
    use quipu::ReactiveReasoner;

    /// The rules just put in force, and what that leaves to do.
    pub(crate) struct Swapped {
        change: RuleChange,
        live: usize,
        rejected: Vec<Rejected>,
    }

    /// Read the stored rules and check them, ready to go in force. A stored
    /// rule that is not usable is named and left out; the others are not
    /// affected.
    fn usable_rules(store: &quipu::Store) -> quipu::Result<(RuleSet, Vec<Rejected>)> {
        let checked = store.stored_rules()?;
        for bad in &checked.rejected {
            eprintln!("reactive reasoner: stored rule NOT live — {bad}");
        }
        store.intern_rule_heads(&checked.ruleset)?;
        Ok((checked.ruleset, checked.rejected))
    }

    /// Register the reactive reasoner over the rules in the shapes table.
    ///
    /// A bad stored rule must not take the server down, and must not pass
    /// unremarked either: the failure mode being avoided is a reasoner that
    /// silently does nothing.
    pub(crate) fn register_reasoner(store: &mut quipu::Store) -> Arc<ReactiveReasoner> {
        let ruleset = match usable_rules(store) {
            Ok((ruleset, _)) => ruleset,
            Err(e) => {
                eprintln!("reactive reasoner starts EMPTY — could not read stored rules: {e}");
                RuleSet::empty(store.base_ns())
            }
        };
        let n = ruleset.len();
        let reasoner = Arc::new(ReactiveReasoner::new(ruleset));
        store.add_observer(reasoner.clone());
        if n > 0 {
            eprintln!(
                "reactive reasoner registered — {n} Datalog rule(s) re-derive on every write"
            );
        } else {
            eprintln!("reactive reasoner registered (0 rules) — /shapes loads take effect live");
        }
        reasoner
    }

    /// Put the stored rules in force. Call it in the writer turn that changed
    /// them.
    pub(crate) fn swap(
        store: &quipu::Store,
        reasoner: &ReactiveReasoner,
    ) -> quipu::Result<Swapped> {
        let (ruleset, rejected) = usable_rules(store)?;
        let live = ruleset.len();
        let before = reasoner.reload(ruleset.clone());
        Ok(Swapped {
            change: RuleChange::between(&before, ruleset),
            live,
            rejected,
        })
    }

    /// Settle after a swap and report it as `rules` in the answer, which is
    /// absent when no rule is involved. The shape set is stored by now, so a
    /// failure here is part of the answer, not a refusal.
    pub(crate) fn finish(s: &SharedStore, swapped: quipu::Result<Swapped>, out: &mut JsonValue) {
        let report = swapped.and_then(|swapped| {
            if swapped.live == 0 && swapped.rejected.is_empty() && swapped.change.is_empty() {
                return Ok(None);
            }
            let settled = run(s, &swapped.change)?;
            let mut report = settled_json(&settled);
            report["live"] = json!(swapped.live);
            report["rejected"] = rejected_json(&swapped.rejected);
            eprintln!(
                "reactive reasoner reloaded — {} Datalog rule(s) live, {} fact(s) asserted, {} retracted",
                swapped.live, settled.asserted, settled.retracted
            );
            Ok(Some(report))
        });
        match report {
            Ok(None) => {}
            Ok(Some(report)) => out["rules"] = report,
            Err(e) => {
                eprintln!("reactive reasoner: the stored rules are not settled: {e}");
                out["rules"] = json!({"error": e.to_string()});
            }
        }
    }

    fn run(s: &SharedStore, change: &RuleChange) -> quipu::Result<Settled> {
        let stored = Arc::new(RuleSet::empty(""));
        let settled = settle(&mut Serving { store: s, stored }, change)?;
        for (graph, error) in &settled.unfinished {
            eprintln!("derivations in <{graph}> are incomplete and marked so: {error}");
        }
        Ok(settled)
    }

    /// Finish what a settlement left undone when the last process stopped.
    pub(crate) fn resume(s: &SharedStore) {
        let Some(reasoner) = &s.reasoner else {
            return;
        };
        let rules = RuleSet::clone(&reasoner.rules());
        let change = RuleChange::pending(&s.lock(), rules);
        match change {
            Ok(change) if change.is_empty() => {}
            Ok(change) => {
                let s = s.clone();
                std::thread::spawn(move || match run(&s, &change) {
                    Ok(done) => eprintln!(
                        "resumed an interrupted rule change: {} fact(s) asserted, {} retracted",
                        done.asserted, done.retracted
                    ),
                    Err(e) => eprintln!("could not resume an interrupted rule change: {e}"),
                });
            }
            Err(e) => eprintln!("could not look for interrupted rule changes: {e}"),
        }
    }
}
