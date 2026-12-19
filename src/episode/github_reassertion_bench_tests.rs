//! Production-shaped write cost of re-sending an unchanged repository node.
//!
//! The deployed producer re-sends the repository in every delivery; the
//! busiest repository carries about 100,000 deliveries. Each mode starts from
//! the batch fixture plus `EPISODE_REPO_CLAIMS` earlier re-assertions of the
//! repository's values, in that mode's layout, then times further deliveries.
use super::github_scaling_tests::{GRAPH, NS, batched_episode, fixture};
use crate::store::claim_owners::LEGACY_ROWS;
use serde_json::json;
use std::time::Instant;

const COMPACTION: &str = include_str!("../../scripts/claim-owners/compaction.sql");

fn delivery(n: usize) -> serde_json::Value {
    let mut payload = batched_episode(n, 1);
    payload["nodes"].as_array_mut().unwrap().push(json!({
        "name": "github.R_repo", "type": "GitHubRepository", "description": "example/project"}));
    payload
}

/// Copy the repository's current values into `claims` earlier episode
/// transactions, as repeated identical deliveries left them before.
fn repeat_repository_claims(store: &crate::Store, claims: usize) {
    let repo = store
        .lookup(&format!("{NS}github.R_repo"))
        .unwrap()
        .unwrap();
    store
        .conn
        .execute_batch(&format!(
            "BEGIN;
             CREATE TEMP TABLE claim_tx AS WITH RECURSIVE n(i) AS
               (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<{claims}) SELECT i FROM n;
             INSERT INTO transactions(timestamp, source)
               SELECT '2026-11-30T00:00:00Z', 'episode:history-' || i FROM claim_tx;
             INSERT OR IGNORE INTO facts(e,a,v,g,tx,valid_from,op)
               SELECT f.e, f.a, f.v, f.g, t.id, f.valid_from, 1
               FROM (SELECT e, a, v, g, MIN(valid_from) AS valid_from FROM facts WHERE e={repo}
                 AND valid_to IS NULL AND op=1 AND substr(v,1,1)<>X'00' GROUP BY e, a, v, g) f,
               (SELECT id FROM transactions WHERE source LIKE 'episode:history-%') t;
             DROP TABLE claim_tx;
             COMMIT;"
        ))
        .unwrap();
}

fn count(store: &crate::Store, sql: &str) -> i64 {
    store.conn.query_row(sql, [], |r| r.get(0)).unwrap()
}

fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}

#[test]
#[ignore = "explicit production-shaped re-assertion benchmark"]
fn github_reassertion_bench() {
    let size = std::env::var("EPISODE_SCALE_SIZE").map_or(300_000, |s| s.parse().unwrap());
    let claims: usize =
        std::env::var("EPISODE_REPO_CLAIMS").map_or(100_000, |s| s.parse().unwrap());
    let samples: usize = std::env::var("EPISODE_SCALE_SAMPLES").map_or(20, |s| s.parse().unwrap());
    for legacy in [true, false] {
        LEGACY_ROWS.with(|flag| flag.set(legacy));
        let (_dir, mut store) = fixture(size);
        crate::tool_episode(&mut store, &delivery(800_000)).unwrap();
        repeat_repository_claims(&store, claims);
        if !legacy {
            let (_, apply) = COMPACTION.split_once("-- @apply").unwrap();
            store
                .conn
                .execute_batch(&format!("BEGIN;{apply}COMMIT;"))
                .unwrap();
        }
        let graph = store.lookup(GRAPH).unwrap().unwrap();
        let repo = store
            .lookup(&format!("{NS}github.R_repo"))
            .unwrap()
            .unwrap();
        let current = format!(
            "SELECT COUNT(*) FROM facts WHERE g={graph} AND e={repo} AND op=1 AND valid_to IS NULL"
        );
        let (mut write, mut scan, mut facts_rows, mut owner_rows) =
            (vec![], vec![], vec![], vec![]);
        for n in 0..=samples {
            let facts0 = count(&store, "SELECT COUNT(*) FROM facts");
            let owners0 = count(&store, "SELECT COUNT(*) FROM claim_owners");
            let started = Instant::now();
            let result = crate::tool_episode(&mut store, &delivery(900_000 + n)).unwrap();
            let elapsed = started.elapsed().as_secs_f64();
            assert_eq!(result["outcome"], "created", "{result}");
            let started = Instant::now();
            let _ = count(&store, &current);
            let scanned = started.elapsed().as_secs_f64();
            if n > 0 {
                write.push(elapsed);
                scan.push(scanned);
                facts_rows.push((count(&store, "SELECT COUNT(*) FROM facts") - facts0) as f64);
                owner_rows
                    .push((count(&store, "SELECT COUNT(*) FROM claim_owners") - owners0) as f64);
            }
        }
        println!(
            "github_reassertion layout={} claims={claims} repo_current_rows={} \
             write_median_s={:.4} facts_rows_per_delivery={} claim_owner_rows_per_delivery={} \
             repo_current_scan_median_ms={:.3}",
            if legacy { "before" } else { "after" },
            count(&store, &current),
            median(write),
            median(facts_rows),
            median(owner_rows),
            median(scan) * 1000.0
        );
    }
    LEGACY_ROWS.with(|flag| flag.set(false));
}
