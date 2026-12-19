use super::*;
use proptest::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

// Each adjacency entry sorts like the walk's index scan: outgoing rows by
// (predicate, encoded reference), then incoming rows by (predicate, numeric ID).
type Lists = BTreeMap<i64, Vec<(u8, i64, [u8; 8], i64)>>;

const PREDICATES: [&str; 4] = [OWL_SAME_AS, "urn:p", "urn:q", "urn:r"];
const DIRECTIONS: [&str; 3] = ["out", "in", "both"];

/// A fan of fresh leaves attached to one core node, sized near the hub
/// guard so that generated cases land on both sides of it.
#[derive(Clone, Debug)]
struct Fan {
    node: usize,
    size: usize,
    kind: usize,
    outward: bool,
}

#[derive(Clone, Debug)]
struct Case {
    n: usize,
    seeds: usize,
    limit: usize,
    hops: usize,
    direction: usize,
    edges: BTreeSet<(usize, usize, usize)>,
    typed: BTreeSet<usize>,
    fans: Vec<Fan>,
}

// Re-scan each list from the beginning on every turn, choosing the
// first still-unseen target in index order.
fn rounds(
    sources: &[i64],
    lists: &Lists,
    distance: &mut BTreeMap<i64, usize>,
    hop: usize,
    limit: usize,
) -> Vec<i64> {
    let mut added = Vec::new();
    loop {
        let before = added.len();
        for from in sources {
            if distance.len() == limit {
                return added;
            }
            if let Some(&(.., to)) = lists
                .get(from)
                .into_iter()
                .flatten()
                .find(|(.., to)| !distance.contains_key(to))
            {
                distance.insert(to, hop);
                added.push(to);
            }
        }
        if before == added.len() {
            return added;
        }
    }
}

/// Plain layered BFS. Identity edges are free; a non-seed node whose
/// total asserted reference degree exceeds the hub guard is never
/// expanded along ordinary edges. Returns distances and the hub count.
fn reference(
    mut ring: Vec<i64>,
    aliases: &Lists,
    ordinary: &Lists,
    heavy: &BTreeSet<i64>,
    hops: usize,
    limit: usize,
) -> (BTreeMap<i64, usize>, usize) {
    let seeds: BTreeSet<_> = ring.iter().copied().collect();
    let mut distance = ring.iter().map(|&id| (id, 0)).collect();
    let mut hubs = 0;
    for hop in 0..=hops {
        let mut front = ring.clone();
        while !front.is_empty() {
            front = rounds(&front, aliases, &mut distance, hop, limit);
            ring.extend_from_slice(&front);
        }
        if hop == hops {
            break;
        }
        let sources: Vec<_> = ring
            .iter()
            .copied()
            .filter(|id| seeds.contains(id) || !heavy.contains(id))
            .collect();
        hubs += ring.len() - sources.len();
        ring = rounds(&sources, ordinary, &mut distance, hop + 1, limit);
    }
    (distance, hubs)
}

fn cases() -> impl Strategy<Value = Case> {
    (6usize..=30, 2usize..=4).prop_flat_map(|(n, seeds)| {
        // Favor walkable edges so identity components leave room for later hops.
        let kind = prop_oneof![
            1 => Just(0usize), 3 => Just(1usize), 2 => Just(2usize), 1 => Just(3usize)
        ];
        let fan = (0..n, 120usize..=180, 1usize..=3, any::<bool>()).prop_map(
            |(node, size, kind, outward)| Fan {
                node,
                size,
                kind,
                outward,
            },
        );
        // Half the cases cap the walk within a few nodes of the seed count.
        let slack = prop_oneof![1 => 0usize..=3, 1 => 4usize..=700];
        (
            slack,
            1usize..=4,
            0usize..3,
            prop::collection::btree_set((0..n, kind, 0..n), n..=5 * n),
            prop::collection::btree_set(0..n, 1..=n / 2),
            prop::collection::vec(fan, 0..=3),
        )
            .prop_map(move |(slack, hops, direction, edges, typed, fans)| Case {
                n,
                seeds,
                limit: seeds + slack,
                hops,
                direction,
                edges,
                typed,
                fans,
            })
    })
}

fn check(case: &Case) -> std::result::Result<(), TestCaseError> {
    let mut store = ready();
    let mut names: Vec<_> = (0..case.n).map(|i| format!("urn:node:{i:02}")).collect();
    let mut edges: Vec<_> = case.edges.iter().copied().collect();
    for (f, fan) in case.fans.iter().enumerate() {
        for leaf in 0..fan.size {
            let index = names.len();
            names.push(format!("urn:leaf:{f}:{leaf:03}"));
            edges.push(if fan.outward {
                (fan.node, fan.kind, index)
            } else {
                (index, fan.kind, fan.node)
            });
        }
    }
    let ids: Vec<_> = names
        .iter()
        .map(|name| store.intern(name).unwrap())
        .collect();
    let predicates: Vec<_> = PREDICATES
        .iter()
        .map(|p| store.intern(p).unwrap())
        .collect();
    let mut data: Vec<_> = names[..case.seeds]
        .iter()
        .map(|name| fact(&store, name, RDFS_LABEL, "engine"))
        .collect();
    let mut degree = BTreeMap::<i64, usize>::new();
    for &i in &case.typed {
        data.push(fact(&store, &names[i], RDF_TYPE, "urn:child"));
        *degree.entry(ids[i]).or_default() += 1;
    }
    let walks_out = case.direction != 1;
    let walks_in = case.direction != 0;
    let mut aliases = Lists::new();
    let mut ordinary = Lists::new();
    for (a, k, b) in edges {
        data.push(fact(&store, &names[a], PREDICATES[k], &names[b]));
        let (from, to, p) = (ids[a], ids[b], predicates[k]);
        // The hub guard counts every scanned row, both directions, any predicate.
        *degree.entry(from).or_default() += 1;
        *degree.entry(to).or_default() += 1;
        // Outgoing keys use encoded references. Incoming keys use numeric IDs.
        let (lists, out, inward) = match k {
            0 => (&mut aliases, true, true),
            3 => continue,
            _ => (&mut ordinary, walks_out, walks_in),
        };
        if out {
            lists
                .entry(from)
                .or_default()
                .push((0, p, to.to_le_bytes(), to));
        }
        if inward {
            lists
                .entry(to)
                .or_default()
                .push((1, p, from.to_be_bytes(), from));
        }
    }
    for list in aliases.values_mut().chain(ordinary.values_mut()) {
        list.sort_unstable();
    }
    let heavy = degree
        .into_iter()
        .filter(|&(_, d)| d > walk::HUB)
        .map(|(id, _)| id)
        .collect();
    store.transact(&data, START, None, None).unwrap();
    let mut i = input();
    i["neighborhood"]["direction"] = json!(DIRECTIONS[case.direction]);
    i["neighborhood"]["via"] = json!(["urn:p", "urn:q"]);
    i["neighborhood"]["seed_limit"] = json!(case.seeds);
    i["neighborhood"]["max_hops"] = json!(case.hops);
    i["ontology"]["types"] = json!(["urn:child"]);
    let (actual, eligible, hubs) = prepare(store.search_config(), &i, None)
        .unwrap()
        .with_snapshot(&store, |store, snapshot| {
            walk::bounded_walk(store, snapshot, case.limit)
        })
        .unwrap();
    let seeds = ids[..case.seeds].to_vec();
    let (expected, expected_hubs) =
        reference(seeds, &aliases, &ordinary, &heavy, case.hops, case.limit);
    let matches: BTreeSet<_> = case
        .typed
        .iter()
        .map(|&node| ids[node])
        .filter(|node| expected.get(node).is_some_and(|&d| d > 0))
        .collect();
    prop_assert!(actual.len() <= case.limit.max(case.seeds));
    prop_assert_eq!(actual, expected);
    prop_assert_eq!(eligible, matches);
    prop_assert_eq!(hubs, expected_hubs);
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]
    #[test]
    fn fair_at_every_distance(case in cases()) {
        check(&case)?;
    }
}
