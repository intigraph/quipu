//! A finite-set model standing in for `BTreeSet<String>` under Kani.
//!
//! CBMC cannot unroll the standard B-tree: one intersection of two concrete
//! two-element `BTreeSet<String>`s does not finish in 100 seconds. So under
//! `cfg(kani)` the label lattice and the authority chain import this type in
//! place of the standard set. Their function bodies are the production ones,
//! token for token; only the container is swapped.
//!
//! What that leaves to trust is that this model and the standard set agree.
//! The tests below check that agreement on every pair of subsets of
//! [`UNIVERSE`], for every operation the proofs reach.

use std::marker::PhantomData;

/// The tokens a proof ranges over: the graph wildcard and three plain names.
///
/// The verified code never inspects a token beyond comparing it with another
/// token or with the wildcard, so plain names are interchangeable. Three leave
/// one name outside both operands of any two-singleton counterexample.
pub(crate) const UNIVERSE: [&str; 4] = ["*", "a", "b", "c"];

/// Same name as the type it replaces, so the importing code is unchanged.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct BTreeSet<T> {
    mask: u8,
    token: PhantomData<T>,
}

fn bit(token: &str) -> u8 {
    let mut index = 0;
    while index < UNIVERSE.len() {
        if UNIVERSE[index].as_bytes()[0] == token.as_bytes()[0] {
            return 1 << index;
        }
        index += 1;
    }
    panic!("token outside the proof universe")
}

impl BTreeSet<String> {
    fn from_mask(mask: u8) -> Self {
        Self {
            mask,
            token: PhantomData,
        }
    }

    pub(crate) fn new() -> Self {
        Self::from_mask(0)
    }

    pub(crate) fn len(&self) -> usize {
        self.mask.count_ones() as usize
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.mask == 0
    }

    pub(crate) fn contains(&self, token: &str) -> bool {
        self.mask & bit(token) != 0
    }

    /// Takes the token by value because the standard set does.
    #[allow(clippy::needless_pass_by_value)]
    pub(crate) fn insert(&mut self, token: String) -> bool {
        let added = !self.contains(&token);
        self.mask |= bit(&token);
        added
    }

    pub(crate) fn remove(&mut self, token: &str) -> bool {
        let present = self.contains(token);
        self.mask &= !bit(token);
        present
    }

    pub(crate) fn union(&self, other: &Self) -> Members {
        Members(self.mask | other.mask)
    }

    pub(crate) fn intersection(&self, other: &Self) -> Members {
        Members(self.mask & other.mask)
    }

    /// Present so diagnostics type-check. No proof renders a set, and Kani
    /// reports the panic if one ever does.
    #[cfg(kani)]
    pub(crate) fn iter(&self) -> std::slice::Iter<'_, String> {
        unimplemented!("proofs do not iterate a set")
    }
}

impl FromIterator<String> for BTreeSet<String> {
    fn from_iter<I: IntoIterator<Item = String>>(tokens: I) -> Self {
        let mut set = Self::new();
        for token in tokens {
            set.insert(token);
        }
        set
    }
}

/// The result of a set operation, collected the way the standard one is.
pub(crate) struct Members(u8);

impl Members {
    pub(crate) fn cloned(self) -> Self {
        self
    }

    pub(crate) fn collect(self) -> BTreeSet<String> {
        BTreeSet::from_mask(self.0)
    }
}

#[cfg(kani)]
impl BTreeSet<String> {
    /// Any subset of the universe, without paying the solver for heap strings.
    pub(crate) fn any() -> Self {
        Self::from_mask(kani::any_where(|mask: &u8| *mask < 1 << UNIVERSE.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::{BTreeSet as Model, UNIVERSE};
    use std::collections::BTreeSet as Standard;

    fn chosen(mask: u8) -> impl Iterator<Item = String> {
        (0..UNIVERSE.len())
            .filter(move |i| mask & (1 << i) != 0)
            .map(|i| UNIVERSE[i].to_string())
    }

    /// Same members by every query the proofs use.
    fn same(model: &Model<String>, standard: &Standard<String>) -> bool {
        model.len() == standard.len()
            && model.is_empty() == standard.is_empty()
            && UNIVERSE
                .iter()
                .all(|t| model.contains(t) == standard.contains(*t))
    }

    #[test]
    fn the_model_agrees_with_the_standard_set_on_every_pair_of_subsets() {
        for x in 0..16 {
            let (model, standard): (Model<String>, Standard<String>) =
                (chosen(x).collect(), chosen(x).collect());
            assert!(same(&model, &standard));
            assert!(same(&Model::new(), &Standard::new()));
            for token in UNIVERSE {
                let (mut m, mut s) = (model.clone(), standard.clone());
                assert_eq!(m.insert(token.into()), s.insert(token.into()));
                assert!(same(&m, &s));
                assert_eq!(m.remove(token), s.remove(token));
                assert!(same(&m, &s));
            }
            for y in 0..16 {
                let (model_y, standard_y): (Model<String>, Standard<String>) =
                    (chosen(y).collect(), chosen(y).collect());
                assert_eq!(model == model_y, standard == standard_y);
                assert!(same(
                    &model.union(&model_y).cloned().collect(),
                    &standard.union(&standard_y).cloned().collect()
                ));
                assert!(same(
                    &model.intersection(&model_y).cloned().collect(),
                    &standard.intersection(&standard_y).cloned().collect()
                ));
            }
        }
    }
}
