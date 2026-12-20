//! Same queries, single reader and caller concurrency for both vector paths.
//! Counts refer to rows delivered by the temporal SQL or current copy, not
//! B-tree pages visited. The synthetic store contains no invalid origins.
use super::{Shape, centers, fixture, percentiles, queries};
use crate::{
    Store,
    vector::{KnowledgeVectorStore, members::ROWS_SCORED},
};
use std::collections::BTreeSet;
use std::sync::{Barrier, Mutex};
use std::time::Instant;

const CHANGE: &str = "2026-02-01";
const PAST: &str = "2026-01-15T00:00:00Z";

fn sample(
    store: &Mutex<Store>,
    eligible: &BTreeSet<i64>,
    query: &[f32],
    scoped: bool,
    at: Option<&str>,
    expected: usize,
) -> (f64, f64) {
    ROWS_SCORED.set(0);
    let start = Instant::now();
    let reader = store.lock().unwrap();
    let wait = start.elapsed().as_secs_f64() * 1000.;
    let scan = Instant::now();
    let hits = if scoped {
        reader
            .neighborhood_vectors(query, eligible, at, 10)
            .unwrap()
            .into_iter()
            .map(|(_, m)| m)
            .collect()
    } else {
        reader
            .vector_search_where(query, 10, at, &mut |id| Ok(eligible.contains(&id)))
            .unwrap()
    };
    let elapsed = scan.elapsed().as_secs_f64() * 1000.;
    drop(reader);
    assert_eq!(hits.len(), 10);
    for hit in hits {
        assert!(eligible.contains(&hit.entity_id));
        assert_eq!(hit.valid_to.as_deref(), at.map(|_| CHANGE));
    }
    assert_eq!(ROWS_SCORED.get(), expected);
    (wait, elapsed)
}

// Count versions independently of scoring, outside the timed region.
fn census(store: &Store, eligible: &BTreeSet<i64>, at: Option<&str>, scoped: bool) -> [usize; 4] {
    let sql = "WITH versions AS (
        SELECT entity_id IN (SELECT value FROM json_each(?1)) AS member,
               valid_to IS NOT NULL AS closed,
               CASE WHEN ?2 IS NULL THEN valid_to IS NULL
                    ELSE valid_from<=?2 AND (valid_to IS NULL OR valid_to>?2) END AS visible
        FROM vectors
    ) SELECT sum(visible),sum(visible AND member),sum(closed),sum(visible AND closed)
      FROM versions WHERE member OR NOT ?3";
    let counts: [i64; 4] = store
        .conn
        .query_row(
            sql,
            rusqlite::params![serde_json::json!(eligible).to_string(), at, scoped],
            |r| Ok([r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?]),
        )
        .unwrap();
    counts.map(|n| usize::try_from(n).unwrap())
}

#[test]
#[ignore = "offline synthetic vector profile"]
fn neighborhood_vector_profile() {
    let topics = centers();
    let queries = queries(&topics);
    for rows in super::sizes() {
        let mut store = fixture(
            &Shape {
                rows,
                root_fraction: 0.5,
                clustered: true,
            },
            &topics,
        );
        let eligible: BTreeSet<i64> = store
            .conn
            .prepare("SELECT DISTINCT e FROM facts WHERE g=0 AND e>=10000000 ORDER BY e LIMIT 128")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(eligible.len(), 128);
        // Repair the benchmark's placeholder values for the selected ROOT
        // documents so their exact vector texts can be verified.
        let label = store.intern(crate::namespace::RDFS_LABEL).unwrap();
        store.conn.execute_batch("BEGIN").unwrap();
        for &id in &eligible {
            let text: String = store
                .conn
                .query_row("SELECT text FROM vectors WHERE entity_id=?1", [id], |r| {
                    r.get(0)
                })
                .unwrap();
            store
                .conn
                .execute(
                    "UPDATE facts SET a=?2,v=?3 WHERE e=?1",
                    rusqlite::params![id, label, crate::Value::Str(text).to_bytes()],
                )
                .unwrap();
        }
        let closed = store
            .conn
            .execute(
                "UPDATE vectors SET valid_to=?1 WHERE entity_id%10=0
              OR entity_id IN (SELECT value FROM json_each(?2))",
                rusqlite::params![CHANGE, serde_json::json!(eligible).to_string()],
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO vectors(entity_id,text,embedding,valid_from)
            SELECT entity_id,text,embedding,valid_to FROM vectors WHERE valid_to IS NOT NULL",
                [],
            )
            .unwrap();
        store.conn.execute_batch("COMMIT; ANALYZE").unwrap();
        store.search_config_mut().compact_vectors = true;
        store.ensure_compact_vectors().unwrap();
        assert!(store.search_config().shared_vector_copy);
        let reader = Mutex::new(store);
        for at in [None, Some(PAST)] {
            for callers in [1, 4] {
                for scoped in [false, true] {
                    let [examined, admitted, superseded, scored_closed] =
                        census(&reader.lock().unwrap(), &eligible, at, scoped);
                    assert_eq!(admitted, eligible.len());
                    assert_eq!(examined, if scoped { admitted } else { rows });
                    assert_eq!(scored_closed, if at.is_some() { superseded } else { 0 });
                    let run = |q: &[f32]| sample(&reader, &eligible, q, scoped, at, examined);
                    run(&queries[0]);
                    let barrier = Barrier::new(callers);
                    let samples = std::thread::scope(|s| {
                        let tasks: Vec<_> = (0..callers)
                            .map(|n| {
                                let gate = &barrier;
                                let qs = &queries;
                                s.spawn(move || {
                                    gate.wait();
                                    qs.iter()
                                        .skip(n)
                                        .step_by(callers)
                                        .map(|q| run(q))
                                        .collect::<Vec<_>>()
                                })
                            })
                            .collect();
                        tasks
                            .into_iter()
                            .flat_map(|task| task.join().unwrap())
                            .collect::<Vec<_>>()
                    });
                    let (mut wait, mut scan): (Vec<_>, Vec<_>) = samples.into_iter().unzip();

                    eprintln!(
                        "rows={rows} closed={closed} callers={callers} at={at:?} scoped={scoped} examined={examined} eligible={admitted} superseded={superseded} closed_scored={scored_closed} scored={examined} wait_ms_p50_p95={:.3?} scan_ms_p50_p95={:.3?}",
                        percentiles(&mut wait),
                        percentiles(&mut scan)
                    );
                }
            }
        }
    }
}
