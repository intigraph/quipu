//! Differential check for post-commit index maintenance on GitHub-shaped
//! episodes. One store maintains its keyword documents and resolution label
//! snapshot incrementally after every write; the other receives the same
//! writes with neither index active and builds both from scratch afterwards.
//! Facts, history, keyword index rows, keyword search results and the label
//! snapshot must be identical.
use super::github_scaling_tests::{GRAPH, NS, batched_episode, fixture, reused_subject_episode};
use crate::{Store, Value, namespace};
use serde_json::json;
use std::collections::BTreeSet;

const QUERIES: &[&str] = &[
    "workflow_run",
    "example",
    "project",
    "WFR_7",
    "redescribed",
    "completed",
    "CI",
];

fn corpus() -> Vec<serde_json::Value> {
    let mut writes = vec![
        batched_episode(1, 1),
        batched_episode(2, 2),
        batched_episode(4, 5),
        reused_subject_episode(20),
        batched_episode(30, 10),
    ];
    // A text change on existing subjects: the repository and a run already
    // carrying keyword documents.
    writes.push(json!({"name":"redescribe", "graph":GRAPH, "group_id":"github",
        "nodes":[{"name":"github.R_repo", "type":"GitHubRepository",
                  "description":"example/project redescribed repository"},
                 {"name":"github.WFR_7", "type":"GitHubWorkflowRun",
                  "description":"example/project workflow_run WFR_7 redescribed",
                  "properties":{"githubNodeId":"WFR_7", "githubName":"CI", "commitSha":"a".repeat(40)}}]}));
    writes.push(batched_episode(50, 2));
    writes
}

fn activate_lexical(store: &Store) {
    while !store.backfill_lexical_batch(10_000).unwrap().complete {}
}

fn store(incremental: bool) -> (tempfile::TempDir, Store) {
    let (dir, mut store) = fixture(400);
    store.resolution_config_mut().enabled = true;
    store.resolution_config_mut().cache_labels = incremental;
    if incremental {
        activate_lexical(&store);
        assert!(store.prepare_resolution_index().unwrap());
    }
    for payload in corpus() {
        let result = crate::tool_episode(&mut store, &payload).unwrap();
        assert_ne!(result["outcome"], "refused", "{result}");
    }
    if !incremental {
        activate_lexical(&store);
    }
    (dir, store)
}

/// Episode provenance stamps the wall clock; the two runs differ only there.
fn masked(text: &str) -> String {
    static CLOCK: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?(Z|[+-]\d\d:\d\d)?").unwrap()
    });
    CLOCK.replace_all(text, "<clock>").into_owned()
}

fn rows(store: &Store, sql: &str) -> Vec<Vec<String>> {
    let mut stmt = store.conn.prepare(sql).unwrap();
    let width = stmt.column_count();
    stmt.query_map([], |r| {
        (0..width)
            .map(|i| {
                Ok(match r.get_ref(i)? {
                    rusqlite::types::ValueRef::Null => "NULL".into(),
                    rusqlite::types::ValueRef::Integer(n) => n.to_string(),
                    rusqlite::types::ValueRef::Real(f) => f.to_string(),
                    rusqlite::types::ValueRef::Text(t) => masked(&String::from_utf8_lossy(t)),
                    rusqlite::types::ValueRef::Blob(b) => Value::from_bytes(b)
                        .map_or_else(|_| format!("{b:02x?}"), |v| masked(&format!("{v:?}"))),
                })
            })
            .collect()
    })
    .unwrap()
    .collect::<rusqlite::Result<_>>()
    .unwrap()
}

fn search(store: &Store, graph: i64) -> Vec<Vec<(i64, String, String)>> {
    QUERIES
        .iter()
        .map(|query| {
            store
                .keyword_search_hits_in_graphs(query, 50, None, None, &[0, graph])
                .unwrap()
                .into_iter()
                .map(|h| {
                    let m = h.matched;
                    (m.entity_id, masked(&m.text), format!("{:.9}", m.score))
                })
                .collect()
        })
        .collect()
}

/// Current labels straight from the facts table, never the cached builder.
fn label_oracle(store: &Store) -> BTreeSet<(i64, String)> {
    let label = store
        .lookup(&format!("{}label", namespace::RDFS))
        .unwrap()
        .unwrap();
    let mut stmt = store
        .conn
        .prepare("SELECT e,v FROM facts WHERE a=?1 AND op=1 AND valid_to IS NULL")
        .unwrap();
    stmt.query_map([label], |r| Ok((r.get(0)?, r.get::<_, Vec<u8>>(1)?)))
        .unwrap()
        .filter_map(|r| {
            let (e, v) = r.unwrap();
            match Value::from_bytes(&v).unwrap() {
                Value::Str(s) => Some((e, s.to_lowercase())),
                _ => None,
            }
        })
        .collect()
}

#[test]
fn incremental_index_maintenance_matches_a_fresh_build() {
    let (_a, incremental) = store(true);
    let (_b, fresh) = store(false);

    // Facts and their history: every row, including superseded ones. Only
    // wall-clock timestamps differ between the two runs.
    let facts =
        "SELECT rowid,e,a,v,g,op,valid_to IS NULL,tx,retracted_tx FROM facts ORDER BY rowid";
    assert_eq!(rows(&incremental, facts), rows(&fresh, facts));
    let terms = "SELECT id,iri FROM terms ORDER BY id";
    assert_eq!(rows(&incremental, terms), rows(&fresh, terms));

    // Keyword index: assertion documents and current entity documents.
    let fts = "SELECT rowid,description,graph_id,label,type_names,attributes FROM lexical_fts ORDER BY rowid";
    let documents = rows(&incremental, fts);
    assert_eq!(documents, rows(&fresh, fts));
    assert!(
        documents.iter().any(|row| row[0].starts_with('-')),
        "positive control: entity documents must exist"
    );
    let map = "SELECT entity_id,graph_id,fact_id FROM entity_lexical_documents ORDER BY entity_id,graph_id";
    assert_eq!(rows(&incremental, map), rows(&fresh, map));

    // Reads that depend on the index return the same answers.
    let graph = incremental.lookup(GRAPH).unwrap().unwrap();
    let hits = search(&incremental, graph);
    assert_eq!(hits, search(&fresh, graph));
    assert!(
        hits.iter().all(|h| !h.is_empty()),
        "positive control: every query must match: {hits:?}"
    );
    let redescribed = incremental
        .lookup(&format!("{NS}github.R_repo"))
        .unwrap()
        .unwrap();
    assert!(hits[4].iter().any(|(e, _, _)| *e == redescribed));

    // The resident label snapshot stayed current through every write and
    // equals the labels a fresh scan of either store would read.
    assert_eq!(
        crate::resolution::cache::resident_generation(&incremental),
        Some(incremental.latest_tx_id().unwrap())
    );
    let resident: BTreeSet<_> = crate::resolution::cache::resident_labels(&incremental)
        .unwrap()
        .into_iter()
        .collect();
    assert_eq!(resident, label_oracle(&incremental));
    assert_eq!(resident, label_oracle(&fresh));
}
