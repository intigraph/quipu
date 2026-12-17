//! Synthetic traversal contract only. No search endpoint or store is involved.
#[path = "neighborhood_walk/model.rs"]
mod model;
use model::{Direction::*, Predicate::*, Reason::*, *};

fn request() -> Request {
    Request {
        seeds: vec![0],
        via: [(Object(1), Out)].into(),
        types: [].into(),
        include_seeds: false,
        hops: 2,
    }
}

fn path(result: &Walk, mut node: Id) -> Vec<Id> {
    let mut ids = vec![node];
    while let Some(&(from, step)) = result.parent.get(&node) {
        assert_eq!(step.to, node);
        assert!(ids.len() < result.distance.len());
        ids.push(from);
        node = from;
    }
    ids.reverse();
    ids
}

#[test]
fn convergence_uses_distance_rank_length_then_iri_path() {
    let mut root = Root::default();
    let mut req = request();
    req.seeds = vec![9, 0];
    for (s, o) in [
        (0, 5),
        (0, 8),
        (9, 4),
        (9, 3),
        (3, 8),
        (4, 7),
        (3, 7),
        (5, 6),
    ] {
        root.assert_fact(s, Object(1), o);
    }
    root.assert_fact(5, SameAs, 4);
    root.assert_fact(3, SameAs, 2);
    root.assert_fact(2, Object(1), 7);
    let result = walk(&root, &req);
    assert_eq!(result.status(), "ok");
    assert_eq!(result.eligible, [2, 3, 4, 5, 6, 7, 8].into());
    assert_eq!(path(&result, 8), [0, 8]);
    assert_eq!(path(&result, 6), [9, 4, 5, 6]);
    assert_eq!(path(&result, 7), [9, 3, 7]);
}

#[test]
fn exclude_all_zero_distance_nodes_but_follow_aliases_at_both_rings() {
    let mut root = Root::default();
    root.assert_fact(1, SameAs, 0);
    root.assert_fact(1, SameAs, 2);
    root.assert_fact(0, Object(1), 2);
    root.assert_fact(2, Object(1), 3);
    root.assert_fact(4, SameAs, 3);
    root.assert_fact(4, SameAs, 5);
    root.assert_fact(5, Object(1), 6);
    let mut req = request();
    req.hops = 1;
    let result = walk(&root, &req);
    assert_eq!(result.eligible, [3, 4, 5].into());
    assert_eq!(path(&result, 5), [0, 1, 2, 3, 4, 5]);
    assert_eq!(result.distance[&5], 1);
    req.hops = 0;
    req.include_seeds = true;
    assert_eq!(walk(&root, &req).eligible, [0, 1, 2].into());
}

#[test]
fn expanded_directions_and_asserted_types_preserve_untyped_bridges() {
    let mut root = Root::default();
    root.assert_fact(0, Object(1), 1);
    root.assert_fact(2, Object(2), 1);
    root.assert_fact(1, Object(2), 3);
    root.assert_fact(0, Schema(1), 4);
    root.assert_fact(0, Type, 5);
    root.assert_fact(2, Type, 6);
    let mut req = request();
    req.via
        .extend([(Object(2), In), (Schema(1), Out), (Type, Out)]);
    req.types = [5, 6].into();
    let result = walk(&root, &req);
    assert_eq!(result.distance.len(), 3);
    assert_eq!(result.eligible, [2].into());
    assert_eq!(result.parent[&2].1.direction, In);
    req.types = [7].into();
    let empty = walk(&root, &req);
    assert!(empty.eligible.is_empty());
    assert_eq!(empty.status(), "no_eligible_entities");
    req.seeds.clear();
    assert_eq!(walk(&root, &req).status(), "no_seeds");
}

#[test]
fn hub_degree_includes_inbound_edges_and_keeps_identity() {
    let mut root = Root::default();
    root.assert_fact(0, Object(1), 1);
    root.assert_fact(2, SameAs, 1);
    for id in 3..151 {
        root.assert_fact(1, Object(1), id);
    }
    let exact = walk(&root, &request());
    assert_eq!(exact.status(), "ok");
    assert_eq!(exact.eligible.len(), 150);
    root.assert_fact(1, Object(1), 151);
    let over = walk(&root, &request());
    assert_eq!(over.eligible, [1, 2].into());
    assert_eq!(over.hubs, 1);
    assert_eq!(over.reasons, [Hub].into());
    assert_eq!(over.first_incomplete, Some(2));
}

#[test]
fn shared_node_limit_gives_second_seed_a_turn() {
    let mut req = request();
    req.seeds.push(1);
    req.hops = 1;
    let mut root = Root::default();
    for id in 2..4999 {
        root.assert_fact(0, Object(1), id);
    }
    root.assert_fact(1, Object(1), 6000);
    let exact = walk(&root, &req);
    assert_eq!(exact.distance.len(), 5000);
    assert_eq!(exact.status(), "ok");
    root.assert_fact(0, Object(1), 4999);
    let over = walk(&root, &req);
    assert_eq!(over.distance.len(), 5000);
    assert!(over.eligible.contains(&6000));
    assert!(!over.eligible.contains(&4999));
    assert_eq!(over.reasons, [NodeLimit].into());
    assert_eq!(over.first_incomplete, Some(1));
}

#[test]
fn scanned_budget_includes_rejected_edges_and_detects_unread_outer_alias() {
    let mut req = request();
    req.seeds.push(1);
    req.hops = 1;
    let mut root = Root::default();
    for id in 2..50001 {
        root.assert_fact(0, Object(9), id);
    }
    root.assert_fact(1, Object(1), 60000);
    let exact = walk(&root, &req);
    assert_eq!(exact.scanned, 50000);
    assert_eq!(exact.status(), "ok");
    root.assert_fact(60001, SameAs, 60000);
    let outer = walk(&root, &req);
    assert_eq!(outer.reasons, [EdgeLimit].into());
    assert_eq!(outer.first_incomplete, Some(1));
    assert_eq!(outer.eligible, [60000].into());

    // Even with an unread edge on the first seed, the second got a turn.
    root.assert_fact(0, Object(9), 50001);
    let over = walk(&root, &req);
    assert_eq!(over.scanned, 50000);
    assert_eq!(over.eligible, [60000].into());
    assert_eq!(over.status(), "partial");
    assert_eq!(over.reasons, [EdgeLimit].into());
    assert_eq!(over.first_incomplete, Some(1));
}

#[test]
fn later_hub_skip_preserves_the_first_incomplete_hop() {
    let mut root = Root::default();
    for id in 1..=5000 {
        root.assert_fact(0, Object(1), id);
    }
    for id in 2..=151 {
        root.assert_fact(1, Object(1), id);
    }
    let result = walk(&root, &request());
    assert_eq!(result.reasons, [NodeLimit, Hub].into());
    assert_eq!(result.first_incomplete, Some(1));
    assert_eq!(result.hubs, 1);
}
