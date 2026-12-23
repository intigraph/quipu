//! Kani proofs that delegation only narrows (`just kani`).
//!
//! The laws are stated on [`Authority::permits`], the question the write gate
//! asks, for a graph that may be granted by any, all or none of the links.
//! `docs/design/kani-lattice-proofs.md` gives the bounds and assumptions.

use super::*;
use crate::proof_set::UNIVERSE;

/// The invariant on [`Authority`]: the wildcard stands alone or not at all.
fn well_formed(authority: &Authority) -> bool {
    authority.is_any() || !authority.graphs.contains(ANY_GRAPH)
}

/// Every well-formed authority over the universe. The two proofs below show
/// that no other kind can be built.
fn any_authority() -> Authority {
    let authority = Authority {
        graphs: BTreeSet::any(),
    };
    kani::assume(well_formed(&authority));
    authority
}

/// The constructor, given any grant list of up to three entries, repeats and
/// the wildcard included, is well formed and grants what the list names.
#[kani::proof]
#[kani::unwind(6)]
fn any_grant_list_builds_a_well_formed_authority() {
    let list: [&str; 3] = std::array::from_fn(|_| UNIVERSE[kani::any_where(|i: &usize| *i < 4)]);
    let graph = any_graph();
    let authority = Authority::over(list);
    assert!(well_formed(&authority));
    let only_wildcards = list.iter().all(|g| *g == ANY_GRAPH);
    assert!(authority.permits(graph) == (only_wildcards || list.contains(&graph)));
}

#[kani::proof]
#[kani::unwind(6)]
fn intersection_preserves_well_formedness() {
    let (x, y) = (any_authority(), any_authority());
    assert!(well_formed(&x.intersect(&y)));
}

/// A graph a write may target. The wildcard is a grant, not a graph.
fn any_graph() -> &'static str {
    match kani::any_where(|n: &u8| *n < 3) {
        0 => "a",
        1 => "b",
        _ => "c",
    }
}

#[kani::proof]
#[kani::unwind(6)]
fn intersection_permits_exactly_what_both_permit() {
    let (x, y, graph) = (any_authority(), any_authority(), any_graph());
    let both = x.permits(graph) && y.permits(graph);
    kani::cover!(both);
    assert!(x.intersect(&y).permits(graph) == both);
}

#[kani::proof]
#[kani::unwind(6)]
fn intersection_is_commutative_associative_and_idempotent() {
    let (x, y, z) = (any_authority(), any_authority(), any_authority());
    assert!(x.intersect(&y) == y.intersect(&x));
    assert!(x.intersect(&y).intersect(&z) == x.intersect(&y.intersect(&z)));
    assert!(x.intersect(&x) == x);
}

#[kani::proof]
#[kani::unwind(6)]
fn the_wildcard_is_the_identity() {
    let x = any_authority();
    assert!(x.intersect(&Authority::any()) == x);
    assert!(Authority::any().intersect(&x) == x);
    assert!(Authority::any().permits(any_graph()));
}

#[kani::proof]
#[kani::unwind(6)]
fn an_empty_authority_or_chain_refuses() {
    let (x, graph) = (any_authority(), any_graph());
    assert!(!intersect_chain(&[]).permits(graph));
    assert!(!Authority::none().permits(graph));
    assert!(x.intersect(&Authority::none()).is_empty());
    assert!(Authority::none().intersect(&x).is_empty());
}

#[kani::proof]
#[kani::unwind(6)]
fn a_chain_permits_exactly_what_every_link_permits() {
    let links = [any_authority(), any_authority(), any_authority()];
    let graph = any_graph();
    let every = links.iter().all(|link| link.permits(graph));
    kani::cover!(every);
    assert!(intersect_chain(&links).permits(graph) == every);
}
