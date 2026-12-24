//! Kani proofs of the label-lattice laws (`just kani`).
//!
//! `lattice_props.rs` samples these laws on the freshness axis. Here each law
//! is checked for every value of every axis at once, over the full pair
//! `(value, coverage)`. See `docs/design/kani-lattice-proofs.md` for the bounds
//! and for what is assumed.

use std::mem::forget;

use super::*;
use crate::lattice_kind::KindSet;
use crate::proof_set::UNIVERSE;

/// One axis of the label, with its order written out here rather than derived,
/// so reordering an enum's variants fails a proof instead of moving the order.
trait Axis: Clone + PartialEq {
    fn any() -> Self;
    fn compose(a: &Composed<Self>, b: &Composed<Self>) -> Result<Composed<Self>>;
    fn fold(items: impl Iterator<Item = Option<Self>>) -> Result<Composed<Self>>;
    /// Whether `self` claims or permits no more than `other`.
    fn no_wider_than(&self, other: &Self) -> bool;
    /// Whether the axis defines a composition of these two values.
    fn comparable(&self, _other: &Self) -> bool {
        true
    }
}

macro_rules! via {
    ($compose:ident, $fold:ident) => {
        fn compose(a: &Composed<Self>, b: &Composed<Self>) -> Result<Composed<Self>> {
            a.$compose(b)
        }
        fn fold(items: impl Iterator<Item = Option<Self>>) -> Result<Composed<Self>> {
            $fold(items)
        }
    };
}

impl Axis for Freshness {
    via!(compose_meet, fold_meet);
    fn any() -> Self {
        match kani::any_where(|n: &u8| *n < 3) {
            0 => Self::Stale,
            1 => Self::Recomputing,
            _ => Self::Fresh,
        }
    }
    fn no_wider_than(&self, other: &Self) -> bool {
        let height = |f: &Self| match f {
            Self::Stale => 0,
            Self::Recomputing => 1,
            Self::Fresh => 2,
        };
        height(self) <= height(other)
    }
}

impl Axis for Durability {
    via!(compose_meet, fold_meet);
    fn any() -> Self {
        match kani::any_where(|n: &u8| *n < 3) {
            0 => Self::SoleRecord,
            1 => Self::Reproducible,
            _ => Self::Backed,
        }
    }
    fn no_wider_than(&self, other: &Self) -> bool {
        let height = |d: &Self| match d {
            Self::SoleRecord => 0,
            Self::Reproducible => 1,
            Self::Backed => 2,
        };
        height(self) <= height(other)
    }
}

impl Axis for Trust {
    via!(compose_meet, fold_meet);
    /// Two IRIs, two chains and every `i64` rank.
    fn any() -> Self {
        let iri = if kani::any() { "x" } else { "y" };
        let chain = if kani::any() { "p" } else { "q" };
        Self::new(iri, chain, kani::any())
    }
    fn no_wider_than(&self, other: &Self) -> bool {
        self.chain == other.chain && self.rank <= other.rank
    }
    fn comparable(&self, other: &Self) -> bool {
        self.chain == other.chain
    }
}

/// Obligations accumulate, so "no wider" is "restricts at least as much".
impl Axis for PolicyClass {
    via!(compose_join, fold_join);
    fn any() -> Self {
        Self {
            tokens: BTreeSet::any(),
        }
    }
    fn no_wider_than(&self, other: &Self) -> bool {
        UNIVERSE
            .iter()
            .all(|t| !other.contains(t) || self.contains(t))
    }
}

/// Kinds accumulate: composition may not lose one.
impl Axis for KindSet {
    via!(compose_join, fold_join);
    fn any() -> Self {
        Self::any_set()
    }
    fn no_wider_than(&self, other: &Self) -> bool {
        UNIVERSE
            .iter()
            .all(|t| !other.contains(t) || self.contains(t))
    }
}

fn any_coverage() -> Coverage {
    match kani::any_where(|n: &u8| *n < 4) {
        0 => Coverage::Empty,
        1 => Coverage::None,
        2 => Coverage::Partial,
        _ => Coverage::Full,
    }
}

/// Every pair, including ones no fold produces (a value with `Empty`
/// coverage): the laws need no well-formedness assumption.
fn any_label<T: Axis>() -> Composed<T> {
    Composed {
        value: if kani::any() { Some(T::any()) } else { None },
        coverage: any_coverage(),
    }
}

/// Two orders of composition agree when both refuse or both give one label.
fn agree<T: Axis>(l: &Result<Composed<T>>, r: &Result<Composed<T>>) -> bool {
    match (l, r) {
        (Ok(l), Ok(r)) => l == r,
        (Err(_), Err(_)) => true,
        _ => false,
    }
}

// The laws `forget` what they build: dropping symbolic heap strings costs the
// solver more than the laws do, and leaks are not what is being checked.

fn commutative<T: Axis>() {
    let (a, b) = (any_label::<T>(), any_label::<T>());
    let (ab, ba) = (T::compose(&a, &b), T::compose(&b, &a));
    assert!(agree(&ab, &ba));
    forget((a, b, ab, ba));
}

fn associative<T: Axis>() {
    let (a, b, c) = (any_label::<T>(), any_label::<T>(), any_label::<T>());
    let (ab, bc) = (T::compose(&a, &b), T::compose(&b, &c));
    let left = ab.as_ref().ok().map(|ab| T::compose(ab, &c));
    let right = bc.as_ref().ok().map(|bc| T::compose(&a, bc));
    match (&left, &right) {
        (Some(left), Some(right)) => assert!(agree(left, right)),
        // One grouping refused at its first step; the other must refuse too.
        (Some(other), None) | (None, Some(other)) => assert!(other.is_err()),
        (None, None) => {}
    }
    forget((a, b, c, ab, bc, left, right));
}

fn idempotent<T: Axis>() {
    let a = any_label::<T>();
    let twice = T::compose(&a, &a);
    assert!(matches!(&twice, Ok(label) if *label == a));
    forget((a, twice));
}

fn empty_is_identity<T: Axis>() {
    let (a, empty) = (any_label::<T>(), Composed::empty());
    let (right, left) = (T::compose(&a, &empty), T::compose(&empty, &a));
    assert!(matches!(&right, Ok(label) if *label == a));
    assert!(matches!(&left, Ok(label) if *label == a));
    forget((a, right, left));
}

fn never_widens<T: Axis>() {
    let (a, b) = (any_label::<T>(), any_label::<T>());
    let comparable = match (&a.value, &b.value) {
        (Some(va), Some(vb)) => va.comparable(vb),
        _ => true,
    };
    let composed = T::compose(&a, &b);
    assert!(
        composed.is_ok() == comparable,
        "refuses exactly the incomparable"
    );
    if let Ok(c) = &composed {
        kani::cover!(a.value.is_some() && b.value.is_some());
        for side in [&a, &b] {
            if let Some(declared) = &side.value {
                assert!(matches!(&c.value, Some(v) if v.no_wider_than(declared)));
            }
            // Full says every graph declared, so an undeclared one must show.
            assert!(
                !c.coverage.is_full() || matches!(side.coverage, Coverage::Full | Coverage::Empty)
            );
        }
        let declared = a.value.is_some() || b.value.is_some();
        assert!(c.value.is_some() == declared, "a value nobody declared");
    }
    forget((a, b, composed));
}

/// The label of the chosen graphs, through the production fold. Spelled out
/// per choice so every fold has a concrete length.
fn label_of<T: Axis>(world: &[Option<T>; 3], chosen: [bool; 3]) -> Result<Composed<T>> {
    let g = |i: usize| world[i].clone();
    match chosen {
        [false, false, false] => T::fold([].into_iter()),
        [true, false, false] => T::fold([g(0)].into_iter()),
        [false, true, false] => T::fold([g(1)].into_iter()),
        [false, false, true] => T::fold([g(2)].into_iter()),
        [true, true, false] => T::fold([g(0), g(1)].into_iter()),
        [true, false, true] => T::fold([g(0), g(2)].into_iter()),
        [false, true, true] => T::fold([g(1), g(2)].into_iter()),
        [true, true, true] => T::fold([g(0), g(1), g(2)].into_iter()),
    }
}

/// `label(A ∪ B) = label(A) ⊓ label(B)` for every labelling of three graphs
/// and every pair of datasets over them.
fn homomorphism<T: Axis>() {
    let graph = || kani::any::<bool>().then(T::any);
    let world = [graph(), graph(), graph()];
    let (in_a, in_b): ([bool; 3], [bool; 3]) = (kani::any(), kani::any());
    let in_union = [in_a[0] || in_b[0], in_a[1] || in_b[1], in_a[2] || in_b[2]];
    let (a, b) = (label_of(&world, in_a), label_of(&world, in_b));
    let union = label_of(&world, in_union);
    if let (Ok(la), Ok(lb)) = (&a, &b) {
        let composed = T::compose(la, lb);
        assert!(agree(&union, &composed));
        forget(composed);
    } else {
        assert!(union.is_err(), "a part refused, so the whole must");
    }
    forget((world, a, b, union));
}

/// Stands in for `format!` in the trust refusal: rendering text is most of the
/// solver's work there and no law reads the message.
#[allow(dead_code)] // Named only by `kani::stub`.
fn no_text(_: fmt::Arguments<'_>) -> String {
    String::new()
}

/// Folding two graphs is composing their two labels. Trust carries real
/// strings, and the homomorphism over overlapping datasets did not finish in
/// 400 seconds. This is the part of it the algebraic laws do not already give.
fn fold_is_composition<T: Axis>() {
    let graph = || kani::any::<bool>().then(T::any);
    let (x, y) = (graph(), graph());
    let a = T::fold([x.clone()].into_iter());
    let b = T::fold([y.clone()].into_iter());
    let both = T::fold([x.clone(), y.clone()].into_iter());
    let (Ok(la), Ok(lb)) = (&a, &b) else {
        panic!("one graph has nothing to be incomparable with");
    };
    let composed = T::compose(la, lb);
    assert!(agree(&both, &composed));
    forget((x, y, composed, a, b, both));
}

macro_rules! prove {
    ($($axis:ident: $t:ty, unwind $bound:literal, fold by $name:ident = $law:ident;)*) => {$(
        mod $axis {
            use super::*;
            prove! { @law $t, $bound, is_commutative = commutative }
            prove! { @law $t, $bound, is_associative = associative }
            prove! { @law $t, $bound, is_idempotent = idempotent }
            prove! { @law $t, $bound, has_empty_as_identity = empty_is_identity }
            prove! { @law $t, $bound, composition_never_widens = never_widens }
            prove! { @law $t, $bound, $name = $law }
        }
    )*};
    (@law $t:ty, $bound:literal, $name:ident = $law:ident) => {
        #[kani::proof]
        #[kani::unwind($bound)]
        #[kani::stub(std::fmt::format, no_text)]
        fn $name() {
            $law::<$t>();
        }
    };
}

// Kani fails a proof whose bound is too small to exhaust its loops, so these
// are costs, not assumptions.
prove! {
    freshness: Freshness, unwind 4, fold by label_is_a_homomorphism = homomorphism;
    durability: Durability, unwind 4, fold by label_is_a_homomorphism = homomorphism;
    trust: Trust, unwind 4, fold by folding_two_graphs_composes_them = fold_is_composition;
    policy: PolicyClass, unwind 5, fold by label_is_a_homomorphism = homomorphism;
    kind: KindSet, unwind 5, fold by label_is_a_homomorphism = homomorphism;
}

/// The widening sign error: freshness composed by `max`.
#[derive(Clone, PartialEq)]
struct Widening(Freshness);

impl Meet for Widening {
    fn meet(&self, other: &Self) -> Result<Self> {
        Ok(Self(self.0.max(other.0)))
    }
}

impl Axis for Widening {
    via!(compose_meet, fold_meet);
    fn any() -> Self {
        Self(Freshness::any())
    }
    fn no_wider_than(&self, other: &Self) -> bool {
        self.0.no_wider_than(&other.0)
    }
}

/// The control: the direction law must fail on a meet that widens.
#[kani::proof]
#[kani::unwind(4)]
#[kani::should_panic]
fn a_widening_meet_is_caught() {
    never_widens::<Widening>();
}
