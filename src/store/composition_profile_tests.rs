//! Offline cost attribution for a quiescent, fully published owner copy.
//! No writer, server, arbitrary query input or response logging.
use super::*;
use crate::{
    graph_catalog::{Budget, GraphSet, GraphSetCatalog, Route},
    read_authorization::{AuthorizedRead, ComposedReadAdmission, ComposedReadReservation},
    search_outcome::{
        Operation,
        observation::{Call, Surface},
    },
    store::graph_owner::participant,
    transaction_auth::Identity,
};
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Times {
    attach: Duration,
    precheck: Duration,
    snapshot: Duration,
    view: Duration,
    query: Duration,
    serialize: Duration,
    wall: Duration,
}

impl Times {
    fn other(&self) -> Duration {
        self.wall
            - (self.attach
                + self.precheck
                + self.snapshot
                + self.view
                + self.query
                + self.serialize)
    }

    fn report(&self, members: usize, ok: bool) {
        println!(
            "{}",
            serde_json::json!({
                "members":members, "complete":ok, "deadline_reached":self.wall >= LIMIT,
                "wall_ns":self.wall.as_nanos(), "attach_ns":self.attach.as_nanos(),
                "precheck_ns":self.precheck.as_nanos(), "snapshot_ns":self.snapshot.as_nanos(),
                "view_ns":self.view.as_nanos(), "query_ns":self.query.as_nanos(),
                "serialize_ns":self.serialize.as_nanos(), "other_ns":self.other().as_nanos(),
                "queue_ns":0
            })
        );
    }
}

struct Lab {
    pool: Arc<CompositionPool>,
    admission: ComposedReadAdmission,
    owner: Store,
    mount: Mount,
    routes: [Route; 2],
    revision: u64,
}

impl Lab {
    fn open(main: &str, path: &str, catalog: GraphSetCatalog, graphs: [&str; 2]) -> Result<Self> {
        let legacy = Store::open_read_only(main)?;
        let root = catalog
            .physical()
            .legacy_participant()
            .ok_or_else(|| refused("legacy"))?;
        if legacy.store_id()? != root.store_id
            || legacy.log_epoch()? != root.log_epoch
            || graphs[0] == graphs[1]
        {
            return Err(refused("invalid fixture"));
        }
        let owner = Store::open_read_only(path)?;
        let route = |g: &str| {
            oxrdf::NamedNode::new(g).map_err(|_| refused("invalid member"))?;
            if catalog.member_is_routed(g) != Some(true) {
                return Err(refused("not routed"));
            }
            catalog
                .logical_route(g)
                .ok_or_else(|| refused("missing member"))
        };
        let routes = [route(graphs[0])?, route(graphs[1])?];
        for r in &routes {
            if r.store_id != owner.store_id()? || r.log_epoch != owner.log_epoch()? {
                return Err(refused("owner mismatch"));
            }
        }
        let revision = catalog.physical().revision();
        let legacy_connections = catalog.physical().budget().readers_per_owner as u64 + 2;
        let admission = ComposedReadAdmission::for_graph_sets(
            Arc::new(catalog),
            1024,
            legacy_connections,
            4,
            ComposedReadReservation {
                runtime_bytes: 16 << 20,
                view_bytes: 16 << 20,
                query_bytes: 64 << 20,
                max_response_bytes: 1 << 20,
            },
        )?;
        owner.apply_memory_allocation(admission.allocation())?;
        Ok(Self {
            pool: CompositionPool::new(main, 1, 1)?,
            mount: Mount {
                store_id: owner.store_id()?,
                alias: "set0".into(),
                path: path.into(),
            },
            owner,
            admission,
            routes,
            revision,
        })
    }

    fn run(&self, members: usize) -> (Times, Result<usize>) {
        let mut t = Times::default();
        let routes = &self.routes[..members];
        let mut query = format!(
            "SELECT ?s WHERE {{ GRAPH <{}> {{ ?s ?p ?o }}",
            routes[0].graph
        );
        if members == 1 {
            query.push_str(" } LIMIT 1");
        } else {
            query.push_str(&format!(" GRAPH <{}> {{ ?s ?p ?o }} }}", routes[1].graph));
        }
        let input = serde_json::json!({"query":query});
        // Keep the library outcome in memory so no result metadata is emitted.
        let call = Call::new(Surface::Library, Operation::Query);
        let start = Instant::now();
        let deadline = start + LIMIT;
        let result = call.scope(|| {
            let permit = self.admission.try_reserve()?;
            let mut checkout = self.pool.checkout()?;
            let snapshot = self.owner.conn.unchecked_transaction()?;
            participant::check_read_fence(&self.owner)?;
            let local_tx = self.owner.latest_tx_id()?;
            let reads: Vec<_> = routes
                .iter()
                .map(|route| CapturedRead {
                    route,
                    catalog_revision: self.revision,
                    local_tx,
                    published_tx: local_tx,
                    store: &self.owner,
                    legacy: false,
                })
                .collect();
            let before = Instant::now();
            let check = check_term_spaces(&reads);
            t.precheck = before.elapsed();
            check?;
            let before = Instant::now();
            let capture = checkout.begin_inner(std::slice::from_ref(&self.mount), &mut t.attach);
            t.snapshot = before.elapsed() - t.attach;
            capture?;
            let now = crate::time::epoch_secs();
            let authority = AuthorizedRead::for_central_reader(
                &Identity {
                    principal: "fixture".into(),
                    credential_id: None,
                    auth_class: "legacy_shared_bearer".into(),
                    attestation: Default::default(),
                },
                routes.iter().map(|r| r.graph.clone()).collect(),
                now,
                now + LIMIT.as_secs(),
            )?;
            let before = Instant::now();
            let view = authority.open_attached_cut(&reads, checkout, permit, now, deadline);
            t.view = before.elapsed();
            let view = view?;
            let before = Instant::now();
            let mut encoded = None;
            let mut count = None;
            let response = view.central_response(&input, None, now, |json| {
                encoded = Some(Instant::now());
                count = json["count"].as_u64();
                json
            });
            let end = Instant::now();
            t.query = encoded.unwrap_or(end) - before;
            t.serialize = end - encoded.unwrap_or(end);
            drop(response?);
            drop(view);
            snapshot.rollback()?;
            count
                .map(|n| n as usize)
                .ok_or_else(|| refused("missing count"))
        });
        t.wall = start.elapsed();
        (t, result)
    }
}

#[test]
#[ignore = "requires isolated read-only mounts, see docs/composed-read-profile.md"]
fn offline_composed_phases() {
    let run = || -> Option<()> {
        let mounts = std::fs::read_to_string("/proc/self/mountinfo").ok()?;
        for file in [
            "legacy.db",
            "owner.db",
            "legacy.db-wal",
            "owner.db-wal",
            "legacy.db-shm",
            "owner.db-shm",
            "catalog.json",
            "members",
        ] {
            let path = format!("/input/{file}");
            if !mounts.lines().any(|line| {
                let mut fields = line.split_whitespace();
                fields.nth(4) == Some(&path)
                    && fields
                        .next()
                        .is_some_and(|s| s.split(',').any(|o| o == "ro"))
            }) {
                return None;
            }
        }
        let names = std::fs::read_to_string("/input/members").ok()?;
        let graphs: [&str; 2] = names.lines().collect::<Vec<_>>().try_into().ok()?;
        let catalog = GraphSetCatalog::load_file("/input/catalog.json".as_ref()).ok()?;
        let lab = Lab::open("/input/legacy.db", "/input/owner.db", catalog, graphs).ok()?;
        for members in [1, 2, 1] {
            let (t, result) = lab.run(members);
            t.report(members, result.is_ok());
            if result.is_err() && t.wall < LIMIT {
                return None;
            }
        }
        Some(())
    };
    assert!(run().is_some(), "offline profile unavailable");
}

#[test]
fn synthetic_composed_phases() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name).to_str().unwrap().to_owned();
    let legacy = Store::open(&path("legacy.db")).unwrap();
    let mut owner = Store::create_in_space(&path("owner.db"), 1).unwrap();
    let graphs = ["urn:one", "urn:two"];
    let graph = owner.graph_create(graphs[0]).unwrap();
    owner.graph_create(graphs[1]).unwrap();
    crate::rdf::ingest_assigned_rdf(
        &mut owner,
        b"<urn:s> <urn:p> <urn:o> .".as_slice(),
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-01-01T00:00:00Z",
        None,
        None,
        graph,
    )
    .unwrap();
    let pin = |store: &Store, graph: &str, file: &str| Route {
        graph: graph.into(),
        file_id: file.into(),
        store_id: store.store_id().unwrap(),
        log_epoch: store.log_epoch().unwrap(),
        generation: 1,
        policy: "test".into(),
    };
    let root = crate::schema::ROOT_GRAPH_IRI;
    let catalog = GraphSetCatalog::new(
        1,
        &legacy.store_id().unwrap(),
        vec![GraphSet {
            owner: pin(&owner, graphs[0], "owner"),
            graphs: graphs.map(String::from).to_vec(),
        }],
        Budget {
            max_owners: 1,
            queued_per_owner: 1,
            readers_per_owner: 4,
            max_queued: 1,
            max_connections: 6,
        },
        4,
    )
    .unwrap()
    .with_legacy_graphs(pin(&legacy, root, "legacy"), vec![root.into()])
    .unwrap();
    let lab = Lab::open(&path("legacy.db"), &path("owner.db"), catalog, graphs).unwrap();
    for (members, expected) in [(1, 1), (2, 0), (1, 1)] {
        let (t, result) = lab.run(members);
        t.report(members, result.is_ok());
        assert_eq!(result.unwrap(), expected);
        assert_eq!(
            t.other() + t.attach + t.snapshot + t.precheck + t.view + t.query + t.serialize,
            t.wall
        );
        for phase in [
            t.attach,
            t.snapshot,
            t.precheck,
            t.view,
            t.query,
            t.serialize,
        ] {
            assert!(!phase.is_zero());
        }
        assert!(lab.owner.conn.is_autocommit());
        assert_eq!(lab.pool.idle_len(), 1);
    }
}
