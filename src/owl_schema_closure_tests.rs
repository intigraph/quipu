use super::{Direction::*, Relation::*, State::*, *};

const ALL: Rules = Rules {
    subclasses: true,
    subproperties: true,
    inverses: true,
};
const SOURCE: Source = Source {
    name: "schema",
    version: "v1",
    turtle_digest: "digest-a",
};

fn edge<'a>(subject: &'a str, relation: Relation, object: &'a str) -> Axiom<'a> {
    Axiom {
        subject,
        relation,
        object,
        source: SOURCE,
    }
}

#[test]
fn cyclic_diamond_is_stable_and_shortest_across_roots() {
    let a = edge("a", Subclass, "top");
    let leaf = edge("leaf", Subclass, "a");
    let mut edges = [
        edge("b", Subclass, "top"),
        edge("leaf", Subclass, "b"),
        edge("top", Subclass, "leaf"),
        leaf,
        a,
    ];
    for _ in 0..2 {
        let result = expand([Class("top")], &edges, ALL).unwrap();
        assert_eq!(result.proof(Class("top")), Some((Class("top"), vec![])));
        assert_eq!(
            result.proof(Class("leaf")),
            Some((Class("top"), vec![a, leaf]))
        );
        edges.reverse();
    }
    let result = expand([Class("top"), Class("b")], &edges, ALL).unwrap();
    assert_eq!(
        result.proof(Class("leaf")),
        Some((Class("b"), vec![edges[1]]))
    );
}

#[test]
fn two_inversions_preserve_original_triples_and_restore_direction() {
    let edges = [
        edge("p", Inverse, "q"),
        edge("r", Subproperty, "q"),
        edge("s", Inverse, "r"),
        edge("s", Subproperty, "parent"),
        edge("s", Subclass, "p"),
    ];
    for (d, other) in [(In, Out), (Out, In)] {
        let root = Predicate("p", d);
        let result = expand([root], &edges, ALL).unwrap();
        assert_eq!(
            result.proof(Predicate("r", other)),
            Some((root, edges[..2].to_vec()))
        );
        assert_eq!(
            result.proof(Predicate("s", d)),
            Some((root, edges[..3].to_vec()))
        );
        assert_eq!(result.parents.len(), 4);
        assert_eq!(result.proof(Predicate("s", other)), None);
        assert_eq!(result.proof(Predicate("parent", d)), None);
    }
}

#[test]
fn inverse_cycle_visits_each_orientation_once() {
    let edges = [edge("p", Inverse, "p"), edge("q", Subproperty, "p")];
    let result = expand([Predicate("p", In)], &edges, ALL).unwrap();
    assert_eq!(result.parents.len(), 4);
    assert_eq!(
        result.proof(Predicate("q", Out)),
        Some((Predicate("p", In), edges.to_vec()))
    );
}

#[test]
fn switches_are_independent_and_do_not_synthesize_shortcuts() {
    let roots = [Class("p"), Predicate("p", Out)];
    let edges = [
        edge("a", Subclass, "p"),
        edge("b", Subproperty, "p"),
        edge("c", Inverse, "p"),
    ];
    for mask in 0..8 {
        let rules = Rules {
            subclasses: mask & 1 != 0,
            subproperties: mask & 2 != 0,
            inverses: mask & 4 != 0,
        };
        let result = expand(roots, &edges, rules).unwrap();
        assert_eq!(result.proof(Class("a")).is_some(), rules.subclasses);
        assert_eq!(
            result.proof(Predicate("b", Out)).is_some(),
            rules.subproperties
        );
        assert_eq!(result.proof(Predicate("c", In)).is_some(), rules.inverses);
    }
}

#[test]
fn proofs_retain_selected_versions_without_mixing_snapshots() {
    let old = edge("a", Subclass, "top");
    let new = Axiom {
        source: Source {
            version: "v2",
            turtle_digest: "digest-b",
            ..SOURCE
        },
        ..edge("b", Subclass, "top")
    };
    let other = Axiom {
        source: Source {
            name: "other",
            turtle_digest: "digest-c",
            ..SOURCE
        },
        ..edge("leaf", Subclass, "a")
    };
    let root = Class("top");
    let later = expand([root], &[new, other], ALL).unwrap();
    assert_eq!(later.proof(Class("b")), Some((root, vec![new])));
    assert_eq!(later.proof(Class("leaf")), None);
    let earlier = expand([root], &[old, other], ALL).unwrap();
    assert_eq!(earlier.proof(Class("leaf")), Some((root, vec![old, other])));
    assert_eq!(earlier.proof(Class("b")), None);
    let duplicate = Axiom {
        source: other.source,
        ..old
    };
    for edges in [[old, duplicate], [duplicate, old]] {
        assert_eq!(
            expand([root], &edges, ALL).unwrap().proof(Class("a")),
            Some((root, vec![duplicate]))
        );
    }
}

#[test]
fn cap_counts_unique_reached_states_across_classes_and_orientations() {
    let names: Vec<_> = (0..4097).map(|i| i.to_string()).collect();
    let edges: Vec<_> = names
        .windows(2)
        .map(|pair| edge(&pair[1], Subclass, &pair[0]))
        .collect();
    let roots = [
        Class("0"),
        Class("0"),
        Predicate("0", In),
        Predicate("0", Out),
    ];
    let result = expand(roots, &edges[..4093], ALL).unwrap();
    assert_eq!(result.parents.len(), 4096);
    assert_eq!(result.proof(Class("4093")).unwrap().1.len(), 4093);
    assert_eq!(expand(roots, &edges[..4094], ALL).unwrap_err(), StateLimit);
    assert_eq!(
        expand(names.iter().map(|s| Class(s)), &[], ALL).unwrap_err(),
        StateLimit
    );
}
