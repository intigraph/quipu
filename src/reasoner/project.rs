//! One-pass projection of a rule body against a [`World`].
//!
//! The fixpoint itself runs in datafrog (`evaluate.rs`). This join attributes
//! derived tuples to the rule that produced them, and is the whole derivation
//! for a reactive stratum with no recursion.

use std::collections::{BTreeSet, HashMap};

use super::ast::{Atom, BodyAtom, Rule, Term};
use super::evaluate::World;

/// Project a rule's body against the world and add the resulting head
/// tuples to `out`. This runs one final time after fixpoint to attribute
/// each derived tuple back to the rule that produced it, and is also the
/// reactive path's per-rule re-derivation. General over any body length:
/// positive atoms join left-deep; negated atoms then filter, mirroring the
/// compiled pipeline's stratified antijoin.
pub(super) fn project_rule_body(rule: &Rule, world: &World, out: &mut BTreeSet<(i64, i64)>) {
    let mut positives: Vec<&Atom> = Vec::new();
    let mut negatives: Vec<&Atom> = Vec::new();
    for b in &rule.body {
        match b {
            BodyAtom::Positive(a) => positives.push(a),
            BodyAtom::Negative(a) => negatives.push(a),
        }
    }
    // Facts are binary: an atom of any other arity derives nothing.
    let binary = |a: &Atom| a.args.len() == 2;
    if positives.is_empty() || !binary(&rule.head) || !rule.body.iter().all(|b| binary(b.atom())) {
        return;
    }
    // A row holds one value per variable, in this order.
    let vars = rule.body_vars();
    let slot = |v: &str| vars.iter().position(|b| *b == v);
    // Safety, mirroring compile: a negated atom over a variable no positive
    // atom binds derives nothing rather than something surprising.
    if negatives
        .iter()
        .any(|a| a.vars().any(|v| slot(v).is_none()))
    {
        return;
    }
    let head = |term: &Term| match term {
        Term::Var(v) => slot(v).map(Source::Slot),
        Term::Iri(iri) => world.const_ids.get(iri).copied().map(Source::Constant),
        Term::Str(_) => None,
    };
    let (Some(head0), Some(head1)) = (head(&rule.head.args[0]), head(&rule.head.args[1])) else {
        return;
    };

    // Left-deep join over the positive atoms.
    let mut rows: Vec<Vec<i64>> = vec![Vec::new()];
    let mut bound = 0;
    for atom in &positives {
        let index = AtomIndex::new(atom, world, &vars[..bound]);
        bound += index.new_columns.len();
        let mut next = Vec::new();
        for row in &rows {
            for tuple in index.matches(row) {
                let mut joined = Vec::with_capacity(bound);
                joined.extend_from_slice(row);
                joined.extend(index.new_columns.iter().map(|&column| tuple[column]));
                next.push(joined);
            }
        }
        rows = next;
        if rows.is_empty() {
            return;
        }
    }

    // Negation-as-failure over the world's (lower-stratum-complete) tuples.
    // An absent predicate has no tuples: the negation holds vacuously.
    let negatives: Vec<_> = negatives
        .into_iter()
        .map(|neg| AtomIndex::new(neg, world, &vars))
        .collect();
    for row in rows {
        if negatives.iter().all(|neg| neg.matches(&row).is_empty()) {
            out.insert((head0.value(&row), head1.value(&row)));
        }
    }
}

/// Where one head column's value comes from.
enum Source {
    Constant(i64),
    Slot(usize),
}

impl Source {
    fn value(&self, row: &[i64]) -> i64 {
        match self {
            Self::Constant(id) => *id,
            Self::Slot(slot) => row[*slot],
        }
    }
}

/// One atom's tuples, grouped by every column whose variable is already bound.
///
/// Constants and a repeated new variable are applied while building, so each
/// tuple in a row's group joins with that row. Keying on only one of two bound
/// columns would make a join cost the square of a hub node's degree.
struct AtomIndex {
    /// Per column, the row slot of its already-bound variable.
    key: [Option<usize>; 2],
    /// Columns that bind a new variable, in row order.
    new_columns: Vec<usize>,
    /// Matching tuples by key. An unbound column is 0 in every key.
    groups: HashMap<[i64; 2], Vec<[i64; 2]>>,
}

impl AtomIndex {
    /// Index `atom`, given the variables that rows already bind.
    fn new(atom: &Atom, world: &World, bound: &[&str]) -> Self {
        let mut key = [None; 2];
        let mut new_columns = Vec::new();
        // The term id a column must hold. An IRI that was never interned, like
        // a literal, matches nothing rather than everything: skipping it once
        // made `rdf:type(?x, <Commit>)` match every typed entity.
        let mut pinned = [None; 2];
        let mut satisfiable = true;
        for (column, term) in atom.args.iter().enumerate() {
            match term {
                Term::Var(v) => {
                    key[column] = bound.iter().position(|b| b == v);
                    // `p(?x, ?x)` binds a new `?x` once.
                    if key[column].is_none() && (column == 0 || atom.args[0] != *term) {
                        new_columns.push(column);
                    }
                }
                Term::Iri(iri) => {
                    pinned[column] = world.const_ids.get(iri).copied();
                    satisfiable &= pinned[column].is_some();
                }
                // Facts are `Value::Ref` triples; a literal cannot match one.
                Term::Str(_) => satisfiable = false,
            }
        }
        let repeated = atom.args[0] == atom.args[1];

        let mut groups: HashMap<[i64; 2], Vec<[i64; 2]>> = HashMap::new();
        let tuples = world.tuples.get(&atom.predicate).filter(|_| satisfiable);
        for &(c0, c1) in tuples.into_iter().flatten() {
            let tuple = [c0, c1];
            let selected = (0..2).all(|i| pinned[i].is_none_or(|id| id == tuple[i]));
            if selected && (!repeated || c0 == c1) {
                let group = [0, 1].map(|i| key[i].map_or(0, |_| tuple[i]));
                groups.entry(group).or_default().push(tuple);
            }
        }
        Self {
            key,
            new_columns,
            groups,
        }
    }

    /// The tuples that satisfy the atom under `row`'s bindings.
    fn matches(&self, row: &[i64]) -> &[[i64; 2]] {
        let key = self.key.map(|slot| slot.map_or(0, |slot| row[slot]));
        let found = self.groups.get(&key).map_or(&[][..], Vec::as_slice);
        #[cfg(test)]
        CANDIDATES.with(|n| n.set(n.get() + found.len()));
        found
    }
}

#[cfg(test)]
thread_local! {
    /// Stored tuples visited by joins on this thread, for the cost tests.
    static CANDIDATES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Read and reset the visited-tuple count.
#[cfg(test)]
pub(super) fn take_candidates() -> usize {
    CANDIDATES.with(std::cell::Cell::take)
}
