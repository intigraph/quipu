//! Differential checks for the distinct-value text loader.
use super::load;
use crate::{Fact, Result, Store, Value};
use rusqlite::{OptionalExtension, params};
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

/// The loader as it was before distinct-value seeking: read every claim row
/// in (v, tx) order and keep the first row per term.
fn reference(store: &Store, entity: i64, graph: Option<i64>) -> Result<Vec<Fact>> {
    let rdf_type = store.lookup(crate::namespace::RDF_TYPE)?;
    let locations = ["runs_on", "hosted_on"]
        .map(|name| store.lookup(&format!("{}{name}", store.base_ns())))
        .into_iter()
        .collect::<Result<Vec<_>>>()?;
    let mut facts = Vec::new();
    let mut attribute = i64::MIN;
    let mut next = store
        .conn
        .prepare("SELECT a FROM facts WHERE e=?1 AND a>?2 ORDER BY a LIMIT 1")?;
    while let Some(a) = next
        .query_row(params![entity, attribute], |r| r.get(0))
        .optional()?
    {
        attribute = a;
        let scope = if graph.is_some() { "g=?3" } else { "g!=0" };
        let ranges: &[(&[u8], &[u8])] = if Some(a) == rdf_type {
            &[(&[0], &[1])]
        } else if locations.contains(&Some(a)) {
            &[(&[0], &[5]), (&[6], &[8])]
        } else {
            &[(&[1], &[5]), (&[6], &[8])]
        };
        let sql = format!(
            "SELECT e,a,v,tx,valid_from,valid_to,op FROM facts \
            WHERE e=?1 AND a=?2 AND v>=?4 AND v<?5 AND {scope} \
            AND op=1 AND valid_to IS NULL ORDER BY v,tx"
        );
        let mut stmt = store.conn.prepare(&sql)?;
        for (low, high) in ranges {
            facts.extend(Store::collect_visible_facts(
                &mut stmt,
                params![entity, a, graph.unwrap_or(0), low, high],
            )?);
        }
    }
    Ok(facts)
}

const G: &str = "https://example.org/github";

fn delivery(n: usize, repo_label: &str) -> serde_json::Value {
    json!({"name":format!("delivery-{n}"), "graph":G, "source":"github:delivery",
      "nodes":[
        {"name":"repo", "type":"GitHubRepository", "description":"example/project",
         "properties":{"githubNodeId":"R_1", "githubFullName":repo_label}},
        {"name":format!("activity-{n}"), "type":"GitHubActivity",
         "description":format!("check_run.completed {n}"),
         "properties":{"githubStatus":"completed", "githubRunAttempt":n % 3}}],
      "edges":[{"source":format!("activity-{n}"),"target":"repo","relation":"inGitHubRepository"}]})
}

/// Re-sent nodes, a renamed value, literal aliases, closed early claims, a
/// comment cohort, a value present in two graphs and ROOT-plus-named entities.
fn corpus() -> Store {
    let mut store = Store::open_in_memory_test_ns().unwrap();
    for n in 0..12 {
        let label = if n < 8 {
            "example/project"
        } else {
            "example/renamed"
        };
        crate::tool_episode(&mut store, &delivery(n, label)).unwrap();
    }
    crate::tool_knot(
        &mut store,
        &json!({"turtle":r#"<https://example.org/root-thing> a <https://example.org/Thing> ;
          <http://www.w3.org/2000/01/rdf-schema#label> "Root thing" ;
          <http://www.w3.org/2000/01/rdf-schema#comment> "First", "Second" ;
          <https://example.org/p> "word", "word"@en, 7, false ."#}),
    )
    .unwrap();
    store.graph_create("https://example.org/other").unwrap();
    crate::tool_knot(
        &mut store,
        &json!({"graph":"https://example.org/other",
          "turtle":r#"<https://example.org/root-thing> <https://example.org/p> "word" ;
          <http://www.w3.org/2000/01/rdf-schema#label> "Other name" ."#}),
    )
    .unwrap();
    let repo = store
        .lookup(&format!("{}repo", store.base_ns()))
        .unwrap()
        .unwrap();
    let p = store.intern("https://example.org/alias").unwrap();
    let g = store.lookup(G).unwrap().unwrap();
    let tx = store.latest_tx_id().unwrap();
    // A plain string and its xsd:string alias, asserted in the same graph.
    for value in [
        Value::Str("alias".into()),
        Value::Typed {
            lexical: "alias".into(),
            datatype: "http://www.w3.org/2001/XMLSchema#string".into(),
        },
    ] {
        store
            .conn
            .execute(
                "INSERT INTO facts(e,a,v,g,tx,valid_from,op) VALUES(?1,?2,?3,?4,?5,'2026-12-01',1)",
                params![repo, p, value.to_bytes(), g, tx],
            )
            .unwrap();
    }
    // Close the two earliest claim rows of an unchanged value, so its first
    // visible claim is a later transaction.
    store
        .conn
        .execute(
            "UPDATE facts SET valid_to='2026-12-01' WHERE rowid IN (SELECT rowid FROM facts \
             WHERE e=?1 AND a=(SELECT id FROM terms WHERE iri LIKE '%githubNodeId') ORDER BY tx LIMIT 2)",
            params![repo],
        )
        .unwrap();
    store
}

fn scopes(store: &Store) -> Vec<Option<i64>> {
    let mut scopes = vec![Some(0), None];
    let mut stmt = store
        .conn
        .prepare("SELECT DISTINCT g FROM facts WHERE g!=0")
        .unwrap();
    scopes.extend(
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .map(|g| Some(g.unwrap())),
    );
    scopes
}

fn embed(text: &str) -> [f32; 4] {
    let mut v = [0f32; 4];
    for (i, b) in text.bytes().enumerate() {
        v[i % 4] += f32::from(b);
    }
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-6);
    v.map(|x| x / norm)
}

fn top_k(texts: &BTreeMap<(i64, Option<i64>), String>, query: &str) -> Vec<(i64, Option<i64>)> {
    let q = embed(query);
    let mut ranked: Vec<_> = texts
        .iter()
        .filter(|(_, t)| !t.is_empty())
        .map(|(k, t)| {
            let v = embed(t);
            (k, q.iter().zip(v).map(|(a, b)| a * b).sum::<f32>())
        })
        .collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(b.0)));
    ranked.into_iter().take(5).map(|(k, _)| *k).collect()
}

#[test]
fn distinct_value_loader_matches_full_claim_scan() {
    let store = corpus();
    let mut stmt = store.conn.prepare("SELECT DISTINCT e FROM facts").unwrap();
    let entities: Vec<i64> = stmt
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(|e| e.unwrap())
        .collect();
    let (mut before, mut after) = (BTreeMap::new(), BTreeMap::new());
    for &entity in &entities {
        for graph in scopes(&store) {
            let old = reference(&store, entity, graph).unwrap();
            let new = load(&store, entity, graph).unwrap();
            assert_eq!(new, old, "entity {entity} graph {graph:?}");
            let text =
                |facts: &[Fact]| super::super::text_from_facts(&store, facts, graph).unwrap();
            before.insert((entity, graph), text(&old));
            after.insert((entity, graph), text(&new));
        }
    }
    assert_eq!(before, after);
    assert!(
        after.values().any(|t| t.contains("example/renamed")),
        "corpus exercises a renamed re-sent value"
    );
    for query in [
        "example project",
        "check_run completed",
        "Root thing",
        "alias",
    ] {
        assert_eq!(top_k(&before, query), top_k(&after, query), "query {query}");
    }
}

#[test]
fn repeated_claims_do_not_grow_text_work() {
    let mut store = Store::open_in_memory_test_ns().unwrap();
    crate::tool_episode(&mut store, &delivery(0, "example/project")).unwrap();
    let repo = store
        .lookup(&format!("{}repo", store.base_ns()))
        .unwrap()
        .unwrap();
    let mut steps = Vec::new();
    for claims in [50, 5_000] {
        let have: i64 = store
            .conn
            .query_row("SELECT count(*) FROM transactions", [], |r| r.get(0))
            .unwrap();
        store
            .conn
            .execute_batch(&format!(
                "BEGIN;
                 CREATE TEMP TABLE n AS WITH RECURSIVE n(i) AS
                   (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<{claims}-{have}+1) SELECT i FROM n;
                 INSERT INTO transactions(timestamp) SELECT '2026-12-01' FROM n;
                 DROP TABLE n;
                 INSERT INTO facts(e,a,v,g,tx,valid_from,op)
                   SELECT f.e,f.a,f.v,f.g,t.id,f.valid_from,1 FROM
                   (SELECT DISTINCT e,a,v,g,valid_from FROM facts WHERE e={repo}
                    AND valid_to IS NULL AND substr(v,1,1)<>X'00') f,
                   transactions t WHERE t.id NOT IN (SELECT tx FROM facts WHERE e={repo});
                 COMMIT;"
            ))
            .unwrap();
        let count = Arc::new(AtomicUsize::new(0));
        let observed = Arc::clone(&count);
        store
            .conn
            .progress_handler(
                1,
                Some(move || {
                    observed.fetch_add(1, Ordering::Relaxed);
                    false
                }),
            )
            .unwrap();
        let g = store.lookup(G).unwrap();
        let facts = load(&store, repo, None).unwrap();
        store
            .conn
            .progress_handler(0, None::<fn() -> bool>)
            .unwrap();
        steps.push(count.load(Ordering::Relaxed));
        assert_eq!(facts, reference(&store, repo, None).unwrap());
        assert_eq!(
            load(&store, repo, g).unwrap(),
            reference(&store, repo, g).unwrap()
        );
    }
    assert!(steps[1] < steps[0] * 2, "SQL steps: {steps:?}");
}
