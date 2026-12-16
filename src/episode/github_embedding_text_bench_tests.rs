//! Production-shaped `embedding_text` probe. The deployed producer re-sends
//! the repository node in every delivery, and each delivery leaves another
//! current claim row for every unchanged repository value. The busiest
//! deployed repository had about 100,000 such deliveries.
use super::github_batch_bench_tests::embedding_store;
use super::github_scaling_tests::{GRAPH, NS, batched_episode, phase_values};
use crate::embedding::EmbeddingProvider;
use crate::episode_profile::Phase;
use serde_json::{Value, json};

struct LengthEmbedder;

impl EmbeddingProvider for LengthEmbedder {
    fn embed_text(&self, text: &str) -> crate::Result<Vec<f32>> {
        let seed = text.len() as f32;
        Ok((0..8).map(|i| (seed + i as f32 * 0.1).sin()).collect())
    }

    fn dimension(&self) -> usize {
        8
    }
}

/// `batch` deliveries re-sending the repository node, as deployed.
pub(super) fn delivery(first: usize, batch: usize) -> Value {
    let mut payload = batched_episode(first, batch);
    let repo = json!({"name":"github.R_repo", "type":"GitHubRepository",
        "description":"example/project"});
    payload["nodes"].as_array_mut().unwrap().push(repo);
    payload
}

fn commit(store: &mut crate::Store, payload: &Value, client: &str) {
    let prepared = crate::tool_episode_prepare(store, payload)
        .unwrap()
        .unwrap();
    let result = crate::episode_profile::observe_episode(client, || {
        let _writer = crate::episode_profile::writer_window();
        let result = crate::tool_episode_commit(store, prepared);
        if let Some(work) = store.take_deferred_embed() {
            let vectors: Vec<_> = work
                .texts()
                .into_iter()
                .map(|text| LengthEmbedder.embed_text(text).unwrap())
                .collect();
            store.apply_deferred_embed(&work, &vectors).unwrap();
        }
        result
    });
    assert_eq!(result.unwrap()["outcome"], "created");
}

/// Copy the repository's current text-bearing rows into `claims` earlier
/// deliveries' transactions, as repeated identical claims leave them.
pub(super) fn repeat_repository_claims(store: &crate::Store, claims: usize) {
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
               SELECT '2026-11-30T00:00:00Z', 'github:history' FROM claim_tx;
             INSERT OR IGNORE INTO facts(e,a,v,g,tx,valid_from,op)
               SELECT f.e, f.a, f.v, f.g, t.id, f.valid_from, 1
               FROM (SELECT e, a, v, g, MIN(valid_from) AS valid_from FROM facts WHERE e={repo}
                 AND valid_to IS NULL AND op=1 AND substr(v,1,1)<>X'00' GROUP BY e, a, v, g) f,
               (SELECT id FROM transactions WHERE source='github:history') t;
             DROP TABLE claim_tx;
             COMMIT;"
        ))
        .unwrap_or_else(|e| panic!("claim history: {e}"));
}

fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}

#[test]
#[ignore = "explicit production-shaped embedding_text benchmark"]
fn github_embedding_text_bench() {
    let size = std::env::var("EPISODE_SCALE_SIZE").map_or(300_000, |s| s.parse().unwrap());
    let samples: usize = std::env::var("EPISODE_SCALE_SAMPLES").map_or(10, |s| s.parse().unwrap());
    let claims: usize =
        std::env::var("EPISODE_REPO_CLAIMS").map_or(100_000, |s| s.parse().unwrap());
    let (_dir, mut store) = embedding_store(size);
    commit(&mut store, &delivery(900_000, 1), "github-text-cold");
    repeat_repository_claims(&store, claims);
    let text = Phase::ALL
        .iter()
        .position(|p| *p == Phase::EmbeddingText)
        .unwrap();
    let mut offset = 1_000_000;
    for batch in [1, 2, 5, 10] {
        let client = format!("github-text-{batch}");
        let mut seconds = Vec::new();
        for n in 0..=samples {
            let before = phase_values(&client, "sum")[text];
            commit(&mut store, &delivery(offset + n * batch, batch), &client);
            if n > 0 {
                seconds.push(phase_values(&client, "sum")[text] - before);
            }
        }
        offset += (samples + 1) * batch;
        println!(
            "github_embedding_text batch={batch} claims={claims} median_s={:.6}",
            median(seconds)
        );
    }
    let graph = store.lookup(GRAPH).unwrap().unwrap();
    let repo = store
        .lookup(&format!("{NS}github.R_repo"))
        .unwrap()
        .unwrap();
    assert!(store.entity_in_graph(repo, graph).unwrap());
}
