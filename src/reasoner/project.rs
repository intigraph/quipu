//! One-pass projection of a rule body against a [`World`].
//!
//! The fixpoint itself runs in datafrog (`evaluate.rs`). This join attributes
//! derived tuples to the rule that produced them, and is the whole derivation
//! for a reactive stratum with no recursion.

use std::collections::{BTreeMap, BTreeSet, HashMap};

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
    // Safety, mirroring compile: a negated atom over a variable no positive
    // atom binds derives nothing rather than something surprising.
    let positive_vars: BTreeSet<&str> = positives
        .iter()
        .flat_map(|a| a.args.iter())
        .filter_map(|t| match t {
            Term::Var(v) => Some(v.as_str()),
            _ => None,
        })
        .collect();
    for neg in &negatives {
        for term in &neg.args {
            if let Term::Var(v) = term
                && !positive_vars.contains(v.as_str())
            {
                return;
            }
        }
    }

    let head_tuple = |row: &BTreeMap<&str, i64>| -> Option<(i64, i64)> {
        let mut out_row = [0_i64; 2];
        for (i, term) in rule.head.args.iter().enumerate() {
            out_row[i] = match term {
                Term::Var(v) => row.get(v.as_str()).copied()?,
                Term::Iri(iri) => *world.const_ids.get(iri)?,
                Term::Str(_) => return None,
            };
        }
        Some((out_row[0], out_row[1]))
    };

    // Left-deep join over the positive atoms.
    let mut rows: Vec<BTreeMap<&str, i64>> = vec![BTreeMap::new()];
    let mut bound: BTreeSet<&str> = BTreeSet::new();
    for atom in &positives {
        let index = AtomIndex::new(atom, world, &bound);
        bound.extend(atom.args.iter().filter_map(|t| match t {
            Term::Var(v) => Some(v.as_str()),
            _ => None,
        }));
        let mut next = Vec::new();
        for row in &rows {
            for &(c0, c1) in index.candidates(row) {
                let mut candidate = row.clone();
                if bind_atom(atom, &[c0, c1], world, &mut candidate) {
                    next.push(candidate);
                }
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
        .map(|neg| (neg, AtomIndex::new(neg, world, &positive_vars)))
        .collect();
    'row: for row in rows {
        for (neg, index) in &negatives {
            for &(c0, c1) in index.candidates(&row) {
                let mut probe = row.clone();
                if bind_atom(neg, &[c0, c1], world, &mut probe) {
                    continue 'row;
                }
            }
        }
        if let Some(t) = head_tuple(&row) {
            out.insert(t);
        }
    }
}

/// One atom's tuples, grouped by a column whose variable is already bound, so
/// a join visits matching tuples instead of the whole predicate per row.
struct AtomIndex<'a> {
    /// The already-bound variable the groups are keyed on. `None` keeps every
    /// tuple in one group: nothing is bound yet, or the join is a cross join.
    key: Option<&'a str>,
    groups: HashMap<i64, Vec<(i64, i64)>>,
}

impl<'a> AtomIndex<'a> {
    fn new(atom: &'a Atom, world: &World, bound: &BTreeSet<&str>) -> Self {
        let column = atom.args.iter().enumerate().find_map(|(i, t)| {
            let Term::Var(v) = t else {
                return None;
            };
            bound.contains(v.as_str()).then_some((i, v.as_str()))
        });
        let mut groups: HashMap<i64, Vec<(i64, i64)>> = HashMap::new();
        for &(c0, c1) in world.tuples.get(&atom.predicate).into_iter().flatten() {
            let key = column.map_or(0, |(i, _)| [c0, c1][i]);
            groups.entry(key).or_default().push((c0, c1));
        }
        Self {
            key: column.map(|(_, v)| v),
            groups,
        }
    }

    /// Tuples that can still match `row`; [`bind_atom`] decides which do.
    fn candidates(&self, row: &BTreeMap<&str, i64>) -> &[(i64, i64)] {
        let key = self.key.map_or(0, |v| row[v]);
        self.groups.get(&key).map_or(&[], Vec::as_slice)
    }
}

/// Unify one body atom against one stored tuple.
///
/// Returns false — rejecting the tuple — when a constant column disagrees
/// with the fact, or when an already-bound variable would have to take a
/// second value (the shared-variable check for a two-atom join).
///
/// The constant arm matters: this function used to bind variables and
/// *silently skip* `Term::Iri`, so `rdf:type(?x, <Commit>)` matched every
/// typed entity in the graph and the reactive path derived `GitCommit` for
/// all of them. A constant column is a filter, and an unresolvable constant
/// matches nothing rather than matching everything.
fn bind_atom<'a>(
    atom: &'a Atom,
    row: &[i64],
    world: &World,
    out: &mut BTreeMap<&'a str, i64>,
) -> bool {
    for (term, &val) in atom.args.iter().zip(row.iter()) {
        match term {
            Term::Var(name) => match out.get(name.as_str()) {
                Some(existing) if *existing != val => return false,
                _ => {
                    out.insert(name.as_str(), val);
                }
            },
            Term::Iri(iri) => match world.const_ids.get(iri) {
                Some(&id) if id == val => {}
                _ => return false,
            },
            // Facts are `Value::Ref` triples; a literal cannot match one.
            Term::Str(_) => return false,
        }
    }
    true
}
