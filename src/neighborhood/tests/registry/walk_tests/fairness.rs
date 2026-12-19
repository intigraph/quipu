use super::*;
use proptest::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

type Lists = BTreeMap<i64, Vec<(i64, [u8; 8], i64)>>;
type Graph = (
    usize,
    usize,
    usize,
    BTreeSet<(usize, usize, usize)>,
    BTreeSet<usize>,
);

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
            if let Some(&(_, _, to)) = lists
                .get(from)
                .into_iter()
                .flatten()
                .find(|(_, _, to)| !distance.contains_key(to))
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

fn reference(
    mut ring: Vec<i64>,
    aliases: &Lists,
    ordinary: &Lists,
    limit: usize,
) -> BTreeMap<i64, usize> {
    let mut distance = ring.iter().map(|&id| (id, 0)).collect();
    for hop in 0..=3 {
        let mut front = ring.clone();
        while !front.is_empty() {
            front = rounds(&front, aliases, &mut distance, hop, limit);
            ring.extend_from_slice(&front);
        }
        if hop < 3 {
            ring = rounds(&ring, ordinary, &mut distance, hop + 1, limit);
        }
    }
    distance
}

fn graphs() -> impl Strategy<Value = Graph> {
    (6usize..=30, 2usize..=4).prop_flat_map(|(n, seeds)| {
        // Favor ordinary edges so identity components leave room for later hops.
        let kind = prop_oneof![1 => Just(0usize), 3 => Just(1usize), 2 => Just(2usize)];
        (
            Just(n),
            Just(seeds),
            seeds + 1..n,
            prop::collection::btree_set((0..n, kind, 0..n), n..=5 * n),
            prop::collection::btree_set(0..n, 1..=n / 2),
        )
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]
    #[test]
    fn fair_at_every_distance((n, seeds, limit, edges, typed) in graphs()) {
        let mut store = ready();
        let names: Vec<_> = (0..n).map(|i| format!("urn:node:{i:02}")).collect();
        let ids: Vec<_> = names.iter().map(|name| store.intern(name).unwrap()).collect();
        let mut data: Vec<_> = names[..seeds].iter()
            .map(|name| fact(&store, name, RDFS_LABEL, "engine")).collect();
        for &i in &typed {
            data.push(fact(&store, &names[i], RDF_TYPE, "urn:child"));
        }
        let mut aliases = Lists::new();
        let mut ordinary = Lists::new();
        for (a, k, b) in edges {
            let p = [OWL_SAME_AS, "urn:p", "urn:q"][k];
            data.push(fact(&store, &names[a], p, &names[b]));
            let (from, to) = (ids[a], ids[b]);
            // Outgoing keys use encoded references. Incoming keys use numeric IDs.
            if k == 0 {
                aliases.entry(from).or_default().push((0, to.to_le_bytes(), to));
                aliases.entry(to).or_default().push((1, from.to_be_bytes(), from));
            } else {
                let predicate = store.intern(p).unwrap();
                ordinary.entry(from).or_default().push((predicate, to.to_le_bytes(), to));
            }
        }
        for list in aliases.values_mut().chain(ordinary.values_mut()) {
            list.sort_unstable();
        }
        store.transact(&data, START, None, None).unwrap();
        let mut i = input();
        i["neighborhood"]["direction"] = json!("out");
        i["neighborhood"]["via"] = json!(["urn:p", "urn:q"]);
        i["neighborhood"]["seed_limit"] = json!(seeds);
        i["neighborhood"]["max_hops"] = json!(3);
        i["ontology"]["types"] = json!(["urn:child"]);
        let (actual, eligible) = prepare(store.search_config(), &i, None).unwrap()
            .with_snapshot(&store, |store, snapshot| walk::bounded_walk(store, snapshot, limit)).unwrap();
        let expected = reference(ids[..seeds].to_vec(), &aliases, &ordinary, limit);
        let matches: BTreeSet<_> = typed.into_iter().map(|node| ids[node])
            .filter(|node| expected.get(node).is_some_and(|&d| d > 0)).collect();
        prop_assert_eq!(actual, expected);
        prop_assert_eq!(eligible, matches);
    }
}
