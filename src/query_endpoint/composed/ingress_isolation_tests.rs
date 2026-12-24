//! GitHub ingress and a sibling application write to their own owner files at
//! the same time. The composed read must hold every accepted fact once, in the
//! graph it was sent to, and nothing else.
//!
//! Channels force each overlap, so no assertion depends on timing. Both owners
//! use the same episode names and the same pull request on purpose: a
//! deduplication key or a term that crossed files would lose or move a fact.
use super::*;
use crate::tools::episode_handler::{episode_owner, routed_episode};
use quipu::error::capture_contention::is_transient;
use std::{
    sync::{Barrier, mpsc},
    thread,
};

const SIBLING: &str = "urn:other";
const NS: &str = "https://example.org/github/";
const PROV: &str = "http://www.w3.org/ns/prov#";
const TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";
const LABEL: &str = "http://www.w3.org/2000/01/rdf-schema#label";
/// Bounds a wait that only a regression can reach.
const STUCK: Duration = Duration::from_secs(30);

type Outcome = quipu::Result<String>;

/// Every fact the composed read must return: graph (empty for ROOT), subject,
/// predicate, object.
#[derive(Clone, Default)]
struct Accepted(BTreeSet<[String; 4]>);

impl Accepted {
    fn fact(&mut self, graph: &str, s: &str, p: &str, o: &str) {
        self.0.insert([graph, s, p, o].map(str::to_owned));
    }

    /// What one accepted delivery adds, spelled out instead of read back.
    fn delivery(&mut self, graph: &str, n: u32) {
        let kind = kind(graph);
        let iri = |local: &str| format!("{NS}{local}");
        let (episode, activity, pr) = (
            iri(&format!("episode_delivery-{n}")),
            iri(&format!("activity-{n}")),
            iri("PR_42"),
        );
        let mut add = |s: &str, p: &str, o: &str| self.fact(graph, s, p, o);
        add(&episode, TYPE, &format!("{PROV}Activity"));
        add(&episode, LABEL, &format!("delivery-{n}"));
        add(&episode, &iri("groupId"), kind);
        add(&episode, &iri("contentHash"), "*");
        add(&episode, &format!("{PROV}generatedAtTime"), "*");
        for (node, class, label) in [
            (&pr, "PullRequest", "PR_42"),
            (&activity, "Activity", &format!("activity-{n}")),
        ] {
            add(node, TYPE, &iri(&format!("{kind}{class}")));
            add(node, LABEL, label);
            add(node, &format!("{PROV}wasGeneratedBy"), &episode);
        }
        add(&pr, &iri(&format!("{kind}State")), "open");
        add(&activity, &iri(&format!("{kind}Attempt")), &n.to_string());
        add(&activity, &iri("about"), &pr);
    }

    fn only(&self, graphs: &[&str]) -> Vec<[String; 4]> {
        self.0
            .iter()
            .filter(|fact| graphs.contains(&fact[0].as_str()))
            .cloned()
            .collect()
    }
}

fn kind(graph: &str) -> &'static str {
    if graph == GRAPH { "github" } else { "tracker" }
}

fn delivery(graph: &str, n: u32) -> JsonValue {
    let kind = kind(graph);
    let activity = format!("activity-{n}");
    json!({
        "name":format!("delivery-{n}"), "group_id":kind, "graph":graph,
        "nodes":[
            {"name":"PR_42", "type":format!("{kind}PullRequest"),
                "properties":{format!("{kind}State"):"open"}},
            {"name":activity, "type":format!("{kind}Activity"),
                "properties":{format!("{kind}Attempt"):n}}
        ],
        "edges":[{"source":activity, "relation":"about", "target":"PR_42"}]
    })
}

/// One delivery through the production route: the catalog picks the owner.
fn send(router: &GraphSetRouter, legacy: &SharedStore, graph: &str, n: u32) -> Outcome {
    let input = delivery(graph, n);
    let owner = episode_owner(Some(router), &input)?.expect("both graphs are routed");
    let out = routed_episode(owner, legacy, &input)?;
    Ok(out["outcome"].as_str().unwrap().to_owned())
}

fn fixture() -> (Fx, Accepted) {
    let f = fx(false);
    for graph in [GRAPH, SIBLING] {
        f.router
            .owner(graph)
            .unwrap()
            .update(&BTreeSet::from([graph.to_owned()]), |store| {
                store.set_base_ns(NS);
                Ok(())
            })
            .unwrap();
    }
    f.state.lock().set_base_ns(NS);
    let mut accepted = Accepted::default();
    for graph in [GRAPH, SIBLING] {
        accepted.fact(graph, "urn:s", "urn:p", "answer");
    }
    for (p, o) in [
        ("https://schema.org/parentItem", "urn:item"),
        ("urn:text", "Lab comment"),
        ("urn:author", "lab"),
        ("urn:number", "1"),
        ("urn:created", "2026-01-01"),
        ("urn:kind", "urn:Comment"),
    ] {
        accepted.fact(GRAPH, "urn:comment", p, o);
    }
    accepted.fact(ITEMS, "urn:item", "urn:title", "Lab item");
    (f, accepted)
}

/// A ROOT commit, made through the server's legacy writer.
fn write_policy(f: &Fx, accepted: &mut Accepted, value: &str) {
    quipu::rdf::ingest_rdf_to_graph(
        &mut f.state.lock(),
        format!("<{NS}PR_42> <urn:policy> \"{value}\" .").as_bytes(),
        oxrdfio::RdfFormat::NTriples,
        None,
        "2026-01-01T00:00:00Z",
        None,
        None,
        quipu::schema::ROOT_GRAPH,
    )
    .unwrap();
    accepted.fact("", &format!("{NS}PR_42"), "urn:policy", value);
}

/// All facts of `graphs` and ROOT's policies, sorted. Repeated rows are kept.
async fn view(f: &Fx, graphs: &[&str]) -> Vec<[String; 4]> {
    let named: String = graphs
        .iter()
        .map(|graph| format!("FROM NAMED <{graph}> "))
        .collect();
    let query = format!(
        "SELECT ?g ?s ?p ?o FROM <{}> {named} WHERE {{
            {{ GRAPH ?g {{ ?s ?p ?o }} }} UNION
            {{ ?s ?p ?o . FILTER(?p = <urn:policy>) }} }}",
        quipu::schema::ROOT_GRAPH_IRI
    );
    let input = json!({"query":query, "verbose":true});
    let (status, body) = request(f.state.clone(), input, "", Some("named_bearer")).await;
    let body: JsonValue = serde_json::from_slice(&body).unwrap();
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut rows: Vec<_> = body["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            let mut fact = ["g", "s", "p", "o"].map(|name| match &row[name] {
                JsonValue::Null => String::new(),
                JsonValue::String(text) => text.clone(),
                other => other.to_string(),
            });
            // The server chooses these two values. Their number still counts.
            if fact[2].ends_with("generatedAtTime") || fact[2].ends_with("contentHash") {
                fact[3] = "*".into();
            }
            fact
        })
        .collect();
    rows.sort();
    rows
}

const EVERY: [&str; 4] = ["", GRAPH, ITEMS, SIBLING];

async fn assert_exact(f: &Fx, accepted: &Accepted) {
    assert_eq!(view(f, &EVERY[1..]).await, accepted.only(&EVERY));
}

/// One owner is mid-write with a full queue. Its sibling and ROOT commit and
/// are readable. The refused delivery is redelivered once the queue drains.
#[tokio::test]
async fn overlapping_owner_writes_compose_every_accepted_fact_once() {
    let (f, mut accepted) = fixture();
    // The second pair of contenders is one delivery sent twice.
    for (round, held, free, contenders) in [
        (1, GRAPH, SIBLING, [10, 11]),
        (2, SIBLING, GRAPH, [10, 11]),
        (3, GRAPH, SIBLING, [12, 12]),
        (4, SIBLING, GRAPH, [12, 12]),
    ] {
        let (opened, open) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let router = f.router.clone();
        let holder = thread::spawn(move || {
            let owner = router.owner(held).unwrap();
            owner.update(&BTreeSet::from([held.to_owned()]), |store| {
                opened.send(()).unwrap();
                released
                    .recv_timeout(STUCK)
                    .map_err(|_| quipu::Error::InvalidValue("never released".into()))?;
                let graph = store.committed_graph_id(held)?.unwrap();
                quipu::rdf::ingest_rdf_to_graph(
                    store,
                    format!("<urn:held> <urn:round> \"{round}\" .").as_bytes(),
                    oxrdfio::RdfFormat::NTriples,
                    None,
                    "2026-01-01T00:00:00Z",
                    None,
                    None,
                    graph,
                )?;
                Ok(())
            })
        });
        open.recv_timeout(STUCK).expect("the holder never started");

        // One place is left in the queue, so exactly one contender waits.
        let (done, results) = mpsc::channel();
        let workers = contenders.map(|n| {
            let (router, state, done) = (f.router.clone(), f.state.clone(), done.clone());
            thread::spawn(move || done.send((n, send(&router, &state, held, n))).unwrap())
        });
        let (refused, error) = results.recv_timeout(STUCK).expect("both contenders waited");
        let error = error.expect_err("a delivery committed past the held writer");
        assert!(error.to_string().contains("mailbox full"), "{error}");

        // The sibling and ROOT commit inside the held write.
        assert_eq!(send(&f.router, &f.state, free, round).unwrap(), "created");
        accepted.delivery(free, round);
        write_policy(&f, &mut accepted, &format!("policy-{round}"));
        assert_eq!(view(&f, &[free]).await, accepted.only(&["", free]));
        // A read that needs the held owner refuses. It never omits that owner.
        let refusal = f
            .state
            .central_reads
            .get()
            .unwrap()
            .dataset
            .read(&[GRAPH, SIBLING], Instant::now() + STUCK, |_| Ok(()))
            .expect_err("a read passed the held writer");
        assert!(is_transient(&refusal), "{refusal}");

        release.send(()).unwrap();
        holder.join().unwrap().unwrap();
        accepted.fact(held, "urn:held", "urn:round", &round.to_string());
        let (queued, outcome) = results
            .recv_timeout(STUCK)
            .expect("the queue never drained");
        assert_eq!(outcome.unwrap(), "created");
        accepted.delivery(held, queued);
        for worker in workers {
            worker.join().unwrap();
        }
        // The refused delivery left nothing behind.
        assert_exact(&f, &accepted).await;

        let expected = if refused == queued {
            "unchanged"
        } else {
            "created"
        };
        assert_eq!(send(&f.router, &f.state, held, refused).unwrap(), expected);
        accepted.delivery(held, refused);
        assert_exact(&f, &accepted).await;
    }
    // Neither file interned a term that only the other graph uses.
    for (file, foreign) in [("application.db", "tracker"), ("other.db", "github")] {
        let store = Store::open_read_only(f._dir.path().join(file).to_str().unwrap()).unwrap();
        let own = if foreign == "github" {
            "tracker"
        } else {
            "github"
        };
        assert!(store.lookup(&format!("{NS}{own}State")).unwrap().is_some());
        for term in ["State", "Attempt", "Activity", "PullRequest"] {
            let term = format!("{NS}{foreign}{term}");
            assert_eq!(store.lookup(&term).unwrap(), None, "{file}: {term}");
        }
    }
}

/// Both owners take one delivery twice, all at once, between a composed read's
/// evaluation and its publication.
#[tokio::test]
async fn simultaneous_redeliveries_stay_outside_an_open_composed_read() {
    let (f, mut accepted) = fixture();
    for graph in [GRAPH, SIBLING] {
        assert_eq!(send(&f.router, &f.state, graph, 1).unwrap(), "created");
        accepted.delivery(graph, 1);
    }
    let before = accepted.clone();
    let (done, results) = mpsc::channel();
    let (router, state) = (f.router.clone(), f.state.clone());
    *f.during.lock().unwrap() = Some(Box::new(move || {
        let start = Barrier::new(4);
        thread::scope(|scope| {
            for graph in [GRAPH, GRAPH, SIBLING, SIBLING] {
                let (router, state, start, done) = (&router, &state, &start, done.clone());
                scope.spawn(move || {
                    start.wait();
                    done.send((graph, send(router, state, graph, 2))).unwrap();
                });
            }
        });
    }));
    assert_exact(&f, &before).await;
    let mut outcomes: Vec<_> = results
        .try_iter()
        .map(|(graph, outcome)| (graph, outcome.unwrap()))
        .collect();
    outcomes.sort();
    assert_eq!(
        outcomes,
        [GRAPH, SIBLING]
            .iter()
            .flat_map(|graph| ["created", "unchanged"].map(|o| (*graph, o.to_owned())))
            .collect::<Vec<_>>()
    );
    for graph in [GRAPH, SIBLING] {
        accepted.delivery(graph, 2);
    }
    assert_exact(&f, &accepted).await;
}
