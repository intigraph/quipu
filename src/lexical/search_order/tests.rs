use super::stream_sql;
use crate::{Datum, Op, Store, Value};
use rusqlite::{StatementStatus, params};
use std::collections::HashSet;

const AT: &str = "2026-01-01T00:00:00Z";
const LEGACY: &str = "SELECT f.e, -bm25(lexical_fts,16.0,1.0,1.0,8.0,8.0,1.0), f.rowid
            FROM lexical_fts JOIN facts f ON f.rowid=abs(lexical_fts.rowid)
            WHERE lexical_fts MATCH ?1 AND lexical_fts.rowid>0 AND f.g=0 AND f.op=1
            ORDER BY bm25(lexical_fts,16.0,1.0,1.0,8.0,8.0,1.0), f.e, f.rowid";

fn fixture() -> Store {
    let mut store = Store::open_in_memory().unwrap();
    store.search_config_mut().keyword = true;
    store.embedding_config_mut().auto_embed = false;
    store.initialize_lexical_index().unwrap();
    let label = store
        .intern("http://www.w3.org/2000/01/rdf-schema#label")
        .unwrap();
    // Intern first, then assert in reverse order, so FTS rowid ties disagree
    // with entity-id ties. Duplicate documents exercise entity deduplication.
    let ids: Vec<_> = (0..48)
        .map(|i| store.intern(&format!("urn:document:{i}")).unwrap())
        .collect();
    let facts: Vec<_> = ids
        .into_iter()
        .rev()
        .flat_map(|entity| {
            ["en", "fr"].into_iter().map(move |language| Datum {
                entity,
                attribute: label,
                value: Value::Lang {
                    lexical: "needle".into(),
                    lang: language.into(),
                },
                valid_from: AT.into(),
                valid_to: None,
                op: Op::Assert,
            })
        })
        .collect();
    store.transact(&facts, AT, None, None).unwrap();
    while !store.backfill_lexical_batch(128).unwrap().complete {}
    store
}

fn read(store: &Store, sql: &str) -> (Vec<(i64, f64, i64)>, i32) {
    let mut statement = store.conn.prepare(sql).unwrap();
    let rows = statement
        .query_map(params!["needle"], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    (rows, statement.get_status(StatementStatus::Sort))
}

#[test]
fn rank_stream_eliminates_the_general_sort_without_changing_scores() {
    let store = fixture();
    let (before, sorts_before) = read(&store, LEGACY);
    let (mut after, sorts_after) = read(
        &store,
        &stream_sql(
            "f.e, -bm25(lexical_fts,16.0,1.0,1.0,8.0,8.0,1.0), f.rowid",
            "lexical_fts.rowid>0 AND f.g=0 AND f.op=1",
        ),
    );
    after.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)).then(a.2.cmp(&b.2)));
    assert_eq!(
        before.len(),
        96,
        "positive control must have duplicate score ties"
    );
    assert_eq!(before, after);
    assert!(sorts_before > 0);
    assert_eq!(sorts_after, 0);
}

#[test]
fn limited_search_drains_ties_and_preserves_scope_and_fact_selection() {
    let store = fixture();
    let (legacy, _) = read(&store, LEGACY);
    for scoped in [false, true] {
        let allowed: HashSet<_> = (16..40).map(|i| format!("urn:document:{i}")).collect();
        for limit in [1, 5, 17, 64] {
            let mut seen = HashSet::new();
            let expected: Vec<_> = legacy
                .iter()
                .filter(|(id, _, _)| {
                    (!scoped || allowed.contains(&store.resolve(*id).unwrap())) && seen.insert(*id)
                })
                .take(limit)
                .collect();
            let hits = store
                .keyword_search_hits("needle", limit, Some(AT), scoped.then_some(&allowed))
                .unwrap();
            assert_eq!(hits.len(), expected.len());
            for (hit, (id, score, _)) in hits.iter().zip(expected) {
                assert_eq!(hit.matched.entity_id, *id);
                assert_eq!(hit.matched.score.to_bits(), score.to_bits());
                assert_eq!(hit.language.as_deref(), Some("en"));
                assert_eq!(hit.matched.text, "needle");
                assert!(hit.matched_fields.iter().any(|field| field == "label"));
                assert!(hit.snippet.contains("needle"));
            }
        }
    }
}
