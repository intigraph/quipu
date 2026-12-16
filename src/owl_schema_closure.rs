//! Pure schema expansion over one preselected set of explicit axioms.
//! The caller owns version selection and supplies both orientations for "both".
//! There is no instance graph, inferred relation or cross-request cache here.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

const MAX_STATES: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct Source<'a> {
    pub name: &'a str,
    pub version: &'a str,
    pub turtle_digest: &'a str,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Relation {
    Subclass,
    Subproperty,
    Inverse,
}

/// Preserve the original triple even when following an inverse backwards.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct Axiom<'a> {
    pub subject: &'a str,
    pub relation: Relation,
    pub object: &'a str,
    pub source: Source<'a>,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Direction {
    In,
    Out,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum State<'a> {
    Class(&'a str),
    Predicate(&'a str, Direction),
}

#[derive(Clone, Copy)]
pub(crate) struct Rules {
    pub subclasses: bool,
    pub subproperties: bool,
    pub inverses: bool,
}

#[derive(Debug, PartialEq)]
pub(crate) struct StateLimit;

/// One predecessor per reached state keeps even a long chain linear in space.
#[derive(Debug)]
pub(crate) struct Closure<'a> {
    parents: BTreeMap<State<'a>, Option<(State<'a>, Axiom<'a>)>>,
}

impl<'a> Closure<'a> {
    /// Return the requested root and the ordered assertions from it to the match.
    pub fn proof(&self, mut state: State<'a>) -> Option<(State<'a>, Vec<Axiom<'a>>)> {
        let mut path = Vec::new();
        while let Some((parent, assertion)) = *self.parents.get(&state)? {
            path.push(assertion);
            state = parent;
        }
        path.reverse();
        Some((state, path))
    }
}

/// Multi-source BFS. At equal distance prefer the first root in state order,
/// then the lexicographically first sequence of (destination, original axiom).
/// This also resolves duplicate triples by source name, version and digest.
pub(crate) fn expand<'a>(
    roots: impl IntoIterator<Item = State<'a>>,
    assertions: &[Axiom<'a>],
    rules: Rules,
) -> Result<Closure<'a>, StateLimit> {
    use Direction::{In, Out};
    use Relation::{Inverse, Subclass, Subproperty};
    use State::{Class, Predicate};

    let mut parents = BTreeMap::new();
    for root in roots {
        parents.insert(root, None);
        if parents.len() > MAX_STATES {
            return Err(StateLimit);
        }
    }
    let mut queue: VecDeque<_> = parents.keys().copied().collect();
    let mut edges = BTreeMap::<_, BTreeSet<_>>::new();
    for &axiom in assertions {
        let mut add = |from, to| {
            edges.entry(from).or_default().insert((to, axiom));
        };
        let (s, o) = (axiom.subject, axiom.object);
        match axiom.relation {
            Subclass if rules.subclasses => add(Class(o), Class(s)),
            Subproperty if rules.subproperties => {
                for d in [In, Out] {
                    add(Predicate(o, d), Predicate(s, d));
                }
            }
            Inverse if rules.inverses => {
                for (d, flipped) in [(In, Out), (Out, In)] {
                    add(Predicate(o, d), Predicate(s, flipped));
                    add(Predicate(s, d), Predicate(o, flipped));
                }
            }
            _ => {}
        }
    }

    while let Some(from) = queue.pop_front() {
        let Some(next) = edges.get(&from) else {
            continue;
        };
        for &(to, axiom) in next {
            if let std::collections::btree_map::Entry::Vacant(slot) = parents.entry(to) {
                slot.insert(Some((from, axiom)));
                if parents.len() > MAX_STATES {
                    return Err(StateLimit);
                }
                queue.push_back(to);
            }
        }
    }
    Ok(Closure { parents })
}

#[cfg(test)]
#[path = "owl_schema_closure_tests.rs"]
mod tests;
