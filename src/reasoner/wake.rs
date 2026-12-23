//! Accounting for the rules one write woke.
//!
//! Every woken rule ends as exactly one of finished, skipped or failed, also
//! when an error leaves the evaluation early. This only counts; it decides
//! nothing about evaluation.

use std::collections::BTreeSet;

use super::ast::{Rule, Term};
use super::evaluate::World;
use super::parse::RuleSet;
use crate::write_observation::observers::{self, RuleEvent};

pub(super) struct Wake<'a> {
    ruleset: &'a RuleSet,
    /// Woken rules without an outcome yet.
    pending: BTreeSet<usize>,
    /// The rules being evaluated together now: an error with no rule of its
    /// own belongs to all of them.
    attempted: BTreeSet<usize>,
    /// The error leaving this evaluation already has its rule.
    attributed: bool,
}

impl<'a> Wake<'a> {
    pub(super) fn new(ruleset: &'a RuleSet, woken: &BTreeSet<usize>) -> Self {
        let wake = Self {
            ruleset,
            pending: woken.clone(),
            attempted: woken.clone(),
            attributed: false,
        };
        for &idx in woken {
            wake.record(idx, RuleEvent::Woken);
        }
        wake
    }

    fn record(&self, idx: usize, event: RuleEvent) {
        observers::rule(&self.ruleset.rules[idx].id, event);
    }

    /// These rules are about to be evaluated together.
    pub(super) fn attempt(&mut self, rules: &[usize]) {
        self.attempted = rules.iter().copied().collect();
    }

    /// This rule's own write failed.
    pub(super) fn failed(&mut self, idx: usize) {
        self.attributed = true;
        self.pending.remove(&idx);
        self.record(idx, RuleEvent::Failed);
    }

    /// This rule's derivations are settled. It counts as skipped when it
    /// derived nothing and could not have derived anything.
    pub(super) fn finished(
        &mut self,
        idx: usize,
        asserted: usize,
        retracted: usize,
        derived_nothing: bool,
        world: &World,
    ) {
        observers::tuples(asserted, retracted);
        self.pending.remove(&idx);
        if derived_nothing && cannot_derive(&self.ruleset.rules[idx], world) {
            self.record(idx, RuleEvent::Skipped);
        }
    }
}

impl Drop for Wake<'_> {
    fn drop(&mut self) {
        for &idx in &self.pending {
            let failed = !self.attributed && self.attempted.contains(&idx);
            self.record(
                idx,
                if failed {
                    RuleEvent::Failed
                } else {
                    RuleEvent::Skipped
                },
            );
        }
    }
}

/// Whether no fact could make this rule derive: its head names a constant the
/// store has never interned, or its shape is one the evaluator does not support.
/// A body constant that is not interned is an ordinary empty match instead.
fn cannot_derive(rule: &Rule, world: &World) -> bool {
    let bound = rule.body_vars();
    let unsupported = |term: &Term| matches!(term, Term::Str(_));
    rule.head.args.len() != 2
        || rule.head.args.iter().any(|term| match term {
            Term::Iri(iri) => !world.const_ids.contains_key(iri),
            term => unsupported(term),
        })
        || !rule.body.iter().any(super::BodyAtom::is_positive)
        || rule.body.iter().any(|literal| {
            let atom = literal.atom();
            atom.args.len() != 2
                || atom.args.iter().any(unsupported)
                || (!literal.is_positive() && atom.vars().any(|v| !bound.contains(&v)))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::write_observation::observers::{DATALOG, RuleTally, collect, run, write};

    const RULES: &str = r#"@prefix rule: <http://quipu.local/rule#> .
<urn:r1> a rule:Rule ; rule:id "A" ; rule:head "h(?x, ?y)" ; rule:body "p(?x, ?y)" .
<urn:r2> a rule:Rule ; rule:id "B" ; rule:head "h(?x, ?y)" ; rule:body "p(?x, ?y)" .
<urn:r3> a rule:Rule ; rule:id "C" ; rule:head "h(?x, ?y)" ; rule:body "p(?x, ?y)" ."#;

    /// `(skips, failures)` per rule after `f` leaves an evaluation of all three.
    fn outcomes(f: impl FnOnce(&mut Wake<'_>)) -> Vec<(u64, u64)> {
        let rules = crate::reasoner::parse_rules(RULES, Some("http://ex/")).unwrap();
        let ((), costs) = collect(|| {
            let _write = write();
            run(DATALOG, || {
                f(&mut Wake::new(&rules, &(0..rules.len()).collect()));
            });
        });
        let tallies: Vec<RuleTally> = costs
            .get(DATALOG)
            .unwrap()
            .rules
            .iter()
            .map(|(_, tally)| *tally)
            .collect();
        assert!(tallies.iter().all(|tally| tally.wakes == 1));
        tallies.iter().map(|t| (t.skips, t.failures)).collect()
    }

    #[test]
    fn an_early_error_leaves_every_woken_rule_with_one_outcome() {
        // Before any rule ran, for example an unstratifiable ruleset.
        assert_eq!(outcomes(|_| ()), [(0, 1), (0, 1), (0, 1)]);
        // While loading a stratum: only its rules failed.
        assert_eq!(
            outcomes(|wake| wake.attempt(&[1])),
            [(1, 0), (0, 1), (1, 0)]
        );
        // One rule's own write: the others were not reached.
        assert_eq!(
            outcomes(|wake| {
                wake.attempt(&[0, 1, 2]);
                wake.failed(1);
            }),
            [(1, 0), (0, 1), (1, 0)]
        );
    }
}
