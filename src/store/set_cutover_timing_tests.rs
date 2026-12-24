//! Phase timings for the offline set lifecycle on a synthetic pair.
//!
//! Ignored by default: it writes about a million facts. Run it in release:
//! `QUIPU_SET_TIMING_FACTS=1000000 cargo test --release --lib
//! --no-default-features --features ownership-witness-s3
//! set_cutover::tests::timing -- --ignored --nocapture`
use super::*;
use std::time::Instant;

const BATCH: usize = 10_000;

fn int(i: usize) -> Value {
    Value::Typed {
        lexical: i.to_string(),
        datatype: "http://www.w3.org/2001/XMLSchema#integer".into(),
    }
}

/// Assert `count` distinct facts into `graph`, `BATCH` datums per transaction.
fn bulk(s: &mut Store, graph: &str, from: usize, count: usize) {
    let g = s.graph_create(graph).unwrap();
    let attribute = s.intern("urn:p").unwrap();
    let mut done = 0;
    while done < count {
        let n = BATCH.min(count - done);
        let datums: Vec<_> = (from + done..from + done + n)
            .map(|i| Datum {
                entity: s.intern(&format!("urn:e:{i}")).unwrap(),
                attribute,
                value: int(i),
                valid_from: AT.into(),
                valid_to: None,
                op: Op::Assert,
            })
            .collect();
        s.transact_to_graph(&datums, LATER, None, Some("snapshot:source"), g)
            .unwrap();
        done += n;
    }
}

fn timed<T>(label: &str, f: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let out = f();
    eprintln!("timing {label}: {:.3}s", start.elapsed().as_secs_f64());
    out
}

#[test]
#[ignore = "writes about a million facts; run explicitly for phase timings"]
fn phase_timings_on_a_synthetic_pair() {
    let total: usize = std::env::var("QUIPU_SET_TIMING_FACTS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(30_000);
    let later: usize = std::env::var("QUIPU_SET_TIMING_LATER")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(5_000);
    let per = total / GRAPHS.len();
    eprintln!(
        "timing setup: {total} facts, {per} per member, {later} later writes"
    );
    let mut l = timed("setup: build and prepare the pair", || {
        Lab::prepared_filled(false, None, &|s, g| {
            if GRAPHS.contains(&g) {
                bulk(s, g, 0, per);
            } else {
                bulk(s, g, 0, 1);
            }
        })
    });
    // Writes after the preparation, spread over the members.
    timed("setup: later writes", || {
        for (k, graph) in GRAPHS.iter().enumerate() {
            let share = later / GRAPHS.len() + usize::from(k < later % GRAPHS.len());
            bulk(&mut l.legacy, graph, per + k * later, share);
        }
    });
    // The admission seal: fence, then one current digest per member.
    let binding = binding(&l.owner);
    let jp = l.dir.path().join("coordinator.json");
    let mut journal = Journal::open(&jp, &binding).unwrap();
    for graph in GRAPHS {
        let facts = timed(&format!("primitive: legacy export {graph}"), || {
            l.legacy.export_declared_set_member(graph).unwrap()
        });
        timed(&format!("primitive: legacy digest {graph}"), || {
            l.legacy.member_current_digest_of(graph, &facts).unwrap()
        });
        let owner = timed(&format!("primitive: owner export {graph}"), || {
            l.owner.export_routed_graph(graph).unwrap()
        });
        timed(&format!("primitive: owner multiset hash {graph}"), || {
            crate::store::graph_multiset_sha256(graph, &owner)
        });
        timed(&format!("admission: fence {graph}"), || {
            l.legacy.fence_routed_graph(graph, 3, 7).unwrap()
        });
        let digest = timed(&format!("admission: seal digest {graph}"), || {
            current_digest(&l.legacy, graph).unwrap()
        });
        let mut r = Record {
            set_id: l.set_id.clone(),
            member_graph_iri: graph.into(),
            step: Step::Admitted,
            legacy_current_digest: None,
            owner_file_epoch: l.owner.log_epoch().unwrap(),
            tx_id: 0,
            ts: LATER.into(),
        };
        journal.append(r.clone()).unwrap();
        r.step = Step::Fenced;
        r.legacy_current_digest = Some(digest);
        journal.append(r).unwrap();
    }
    drop(journal);
    let start = Instant::now();
    let mut last = start;
    let status = l
        .run(true, |edge| {
            let now = Instant::now();
            eprintln!(
                "timing cutover edge {edge}: +{:.3}s",
                now.duration_since(last).as_secs_f64()
            );
            last = now;
            Ok(())
        })
        .unwrap();
    eprintln!(
        "timing cutover total: {:.3}s",
        start.elapsed().as_secs_f64()
    );
    assert!(status.published);
    for graph in GRAPHS {
        assert_eq!(
            current_digest(&l.owner, graph).unwrap(),
            current_digest(&l.legacy, graph).unwrap()
        );
    }
}

#[test]
fn catch_up_writes_only_the_facts_changed_after_preparation() {
    let mut l = Lab::prepared_filled(false, None, &|s, g| bulk(s, g, 0, 40));
    bulk(&mut l.legacy, GRAPHS[0], 40, 2);
    let binding = binding(&l.owner);
    let mut journal = Journal::open(&l.dir.path().join("coordinator.json"), &binding).unwrap();
    for graph in GRAPHS {
        l.legacy.fence_routed_graph(graph, 3, 7).unwrap();
        let mut r = Record {
            set_id: l.set_id.clone(),
            member_graph_iri: graph.into(),
            step: Step::Admitted,
            legacy_current_digest: None,
            owner_file_epoch: l.owner.log_epoch().unwrap(),
            tx_id: 0,
            ts: LATER.into(),
        };
        journal.append(r.clone()).unwrap();
        r.step = Step::Fenced;
        r.legacy_current_digest = Some(current_digest(&l.legacy, graph).unwrap());
        journal.append(r).unwrap();
    }
    drop(journal);
    let rows = |s: &Store, graph: &str| -> i64 {
        let g = s.committed_graph_id(graph).unwrap().unwrap();
        s.conn
            .query_row("SELECT count(*) FROM facts WHERE g = ?1", [g], |r| r.get(0))
            .unwrap()
    };
    let before: Vec<_> = GRAPHS.iter().map(|g| rows(&l.owner, g)).collect();
    assert!(l.run(true, |_| Ok(())).unwrap().published);
    // Two arrivals in the changed member; no rows at all in unchanged ones.
    assert_eq!(rows(&l.owner, GRAPHS[0]), before[0] + 2);
    for (k, graph) in GRAPHS.iter().enumerate().skip(1) {
        assert_eq!(rows(&l.owner, graph), before[k]);
    }
    for graph in GRAPHS {
        assert_eq!(
            current_digest(&l.owner, graph).unwrap(),
            current_digest(&l.legacy, graph).unwrap()
        );
    }
}
