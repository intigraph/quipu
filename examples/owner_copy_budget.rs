//! Measure the first copy of a routed graph-set owner against the as-of
//! budget (docs/design/as-of-share.md §Budget), on synthetic data.
//!
//! ```text
//! cargo run --release --example owner_copy_budget -- <empty-dir> [facts] [items-per-tx]
//! ```
//!
//! Builds a legacy store and one owner file in `<empty-dir>`. The owner holds a
//! board graph of `facts` current facts (default 2,000,000) and a sibling graph
//! a quarter of that size, which the scan must step over. The copy runs under
//! `Limits::default()`, the limits the server uses, so a board that does not
//! fit is an abort here too. A writer commits to the owner during the read.
//! Building is most of the run and waits on one commit per transaction: use a
//! memory filesystem, or more items (of 20 facts) per transaction.

#[cfg(not(unix))]
fn main() {}

#[cfg(unix)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    unix::run()
}

#[cfg(unix)]
mod unix {
    use std::{
        collections::BTreeSet,
        path::Path,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::{Duration, Instant},
    };

    use quipu::{
        Store,
        asof_share::{Limits, OwnerSpool, Request, cut_owner},
        graph_catalog::{Budget, GraphSet, GraphSetCatalog, Route},
        memory_budget::MemoryAllocation,
        schema::ROOT_GRAPH_IRI,
        store::{
            Datum,
            graph_owner::{GraphSetDataset, GraphSetOwner, GraphSetRouter},
        },
        types::{Op, Value},
    };

    const BOARD: &str = "https://example.org/graph/board";
    const SIBLING: &str = "https://example.org/graph/board-log";
    const T: &str = "2026-01-01T00:00:00Z";
    /// Facts per item.
    const FACTS: usize = 20;

    fn status_mib(field: &str) -> u64 {
        std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|status| {
                status.lines().find_map(|line| {
                    line.strip_prefix(field)
                        .and_then(|rest| rest.trim().trim_end_matches(" kB").parse::<u64>().ok())
                })
            })
            .map_or(0, |kib| kib / 1024)
    }

    fn adopted(root: &Path, name: &str, graphs: &[&str]) -> quipu::Result<Store> {
        let path = root.join(format!("{name}.db"));
        let path = path.to_str().expect("UTF-8 path");
        let store = Store::open(path)?;
        for graph in graphs {
            store.graph_create(graph)?;
        }
        drop(store);
        Store::adopt(path)?;
        Store::open(path)
    }

    /// One item: a link to its parent, one long body and short literals.
    fn item(store: &Store, attributes: &[i64], i: usize) -> quipu::Result<Vec<Datum>> {
        let entity = store.intern(&format!("https://example.org/item/{i:08}"))?;
        let parent = store.intern(&format!("https://example.org/item/{:08}", i / 10))?;
        Ok(attributes
            .iter()
            .enumerate()
            .map(|(n, attribute)| Datum {
                entity,
                attribute: *attribute,
                value: match n {
                    0 => Value::Ref(parent),
                    1 => Value::Str(format!("{i} ").repeat(150)),
                    _ => Value::Str(format!("value {n} of item {i}")),
                },
                valid_from: T.into(),
                valid_to: None,
                op: Op::Assert,
            })
            .collect())
    }

    fn fill(store: &mut Store, graph: &str, facts: usize, items: usize) -> quipu::Result<()> {
        let g = store.graph_create(graph)?;
        let attributes = (0..FACTS)
            .map(|n| store.intern(&format!("https://example.org/ontology/p{n}")))
            .collect::<quipu::Result<Vec<_>>>()?;
        for first in (0..facts / FACTS).step_by(items) {
            let mut datums = Vec::with_capacity(FACTS * items);
            for i in first..(first + items).min(facts / FACTS) {
                datums.extend(item(store, &attributes, i)?);
            }
            store.transact_to_graph(&datums, T, Some("fixture"), Some("measurement"), g)?;
        }
        Ok(())
    }

    fn pin(store: &Store, name: &str, graph: &str) -> quipu::Result<Route> {
        Ok(Route {
            graph: graph.into(),
            file_id: name.into(),
            store_id: store.store_id()?,
            log_epoch: store.log_epoch()?,
            generation: 1,
            policy: "policy-v1".into(),
        })
    }

    fn dataset(
        root: &Path,
        facts: usize,
        items: usize,
        memory: MemoryAllocation,
    ) -> quipu::Result<(GraphSetRouter, GraphSetDataset)> {
        let legacy = adopted(root, "legacy", &[BOARD, SIBLING])?;
        let mut owner = adopted(root, "board", &[BOARD, SIBLING])?;
        let building = Instant::now();
        fill(&mut owner, SIBLING, facts / 4, items)?;
        fill(&mut owner, BOARD, facts, items)?;
        println!("built in {:.0} s", building.elapsed().as_secs_f64());
        let catalog = Arc::new(
            GraphSetCatalog::new(
                1,
                &legacy.store_id()?,
                vec![GraphSet {
                    owner: pin(&owner, "board", BOARD)?,
                    graphs: vec![BOARD.into(), SIBLING.into()],
                }],
                Budget {
                    max_owners: 1,
                    queued_per_owner: 1,
                    readers_per_owner: 1,
                    max_queued: 1,
                    max_connections: 3,
                },
                4,
            )?
            .with_legacy_graphs(
                pin(&legacy, "legacy", ROOT_GRAPH_IRI)?,
                vec![ROOT_GRAPH_IRI.into()],
            )?,
        );
        let owner =
            GraphSetOwner::prepare(catalog.clone(), root, BOARD, owner, "policy-v1", memory)?;
        for graph in [BOARD, SIBLING] {
            legacy.fence_routed_graph(graph, 1, 1)?;
        }
        let router = GraphSetRouter::admit(catalog, &legacy, vec![owner])?;
        let legacy = Arc::new(parking_lot::FairMutex::new(legacy));
        let dataset = GraphSetDataset::from_router(&router, root, legacy, "policy-v1", memory)?;
        Ok((router, dataset))
    }

    pub fn run() -> Result<(), Box<dyn std::error::Error>> {
        let args: Vec<String> = std::env::args().collect();
        let root = Path::new(
            args.get(1)
                .ok_or("usage: <empty-dir> [facts] [items-per-tx]")?,
        )
        .canonicalize()?;
        let facts: usize = args.get(2).map_or(Ok(2_000_000), |n| n.parse())?;
        let items: usize = args.get(3).map_or(Ok(10), |n| n.parse())?;
        if std::fs::read_dir(&root)?.next().is_some() {
            return Err("the directory must be empty".into());
        }
        // The smallest allocation a server accepts for each connection.
        let memory = MemoryAllocation::for_connections(64 * 7, 7)?;
        let (router, dataset) = dataset(&root, facts, items, memory)?;
        let file = std::fs::metadata(root.join("board.db"))?.len();

        let limits = Limits::default();
        let spool_dir = root.join("spool");
        let spool = OwnerSpool::open(&spool_dir, &limits)
            .map_err(|error| format!("no room for the spool: {error:?}"))?;
        let deadline = Instant::now() + Duration::from_secs(10);
        let opening = Instant::now();
        let snapshot = dataset.snapshot_published(&[BOARD], deadline, memory)?;
        let opened = opening.elapsed();
        let request = Request {
            graphs: vec![BOARD.into()],
            context_graphs: Vec::new(),
            tx: None,
            expected_store_id: snapshot.store().store_id()?,
            destination: Default::default(),
        };
        // Reset the peak so it describes the copy alone (Linux clear_refs 5).
        let _ = std::fs::write("/proc/self/clear_refs", "5");
        let before = status_mib("VmRSS:");
        let done = AtomicBool::new(false);
        let started = Instant::now();
        let (cut, commits) = std::thread::scope(|scope| {
            let writer = scope.spawn(|| {
                let owner = router.owner(BOARD).expect("the routed owner");
                let mut commits = 0usize;
                while !done.load(Ordering::Acquire) {
                    owner
                        .update(&BTreeSet::from([BOARD.to_owned()]), |store| {
                            let g = store.graph_create(BOARD)?;
                            let p = store.intern("https://example.org/ontology/p0")?;
                            let datums = item(store, &[p], facts + commits)?;
                            store.transact_to_graph(&datums, T, None, None, g)?;
                            Ok(())
                        })
                        .expect("a write during the copy");
                    commits += 1;
                    std::thread::sleep(Duration::from_millis(100));
                }
                commits
            });
            let cut = cut_owner(snapshot, &request, &spool, &limits);
            done.store(true, Ordering::Release);
            (cut, writer.join().expect("writer"))
        });
        let total = started.elapsed();
        let cut = cut.map_err(|error| format!("the copy did not fit: {error:?}"))?;
        assert_eq!(cut.parts.records, facts);
        let peak = status_mib("VmHWM:");
        let spooled = std::fs::metadata(&cut.spool)?.len();
        let mib = |bytes: u64| bytes / (1 << 20);
        println!(
            "profile: {}\nowner file: {} MiB\nrecords: {}\nparts: {}\n\
             snapshot opened under the commit fence: {:.1} ms\n\
             read phase: {:.1} s (limit {} s)\nread phase and digest merge: {:.1} s\n\
             peak RSS: {peak} MiB, {} MiB over the start\n\
             spool: {} MiB (quota {} MiB)\nowner commits during the copy: {commits}",
            if cfg!(debug_assertions) {
                "debug"
            } else {
                "release"
            },
            mib(file),
            cut.parts.records,
            cut.parts.parts,
            opened.as_secs_f64() * 1e3,
            cut.read_phase.as_secs_f64(),
            limits.read_timeout.as_secs(),
            total.as_secs_f64(),
            peak.saturating_sub(before),
            mib(spooled),
            mib(limits.spool_quota_bytes),
        );
        Ok(())
    }
}
