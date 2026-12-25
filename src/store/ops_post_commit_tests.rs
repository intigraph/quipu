//! A write that infers a type for another node must refresh that node's
//! search text: the caller's datums do not name it.
use std::sync::Arc;

use crate::embedding::EmbeddingProvider;
use crate::{Result, Store};

const NODE: &str = "https://example.org/n1";
const WANTED: [&str; 3] = ["alpha", "Host", "backup"];

struct Flat;
impl EmbeddingProvider for Flat {
    fn dimension(&self) -> usize {
        2
    }
    fn embed_text(&self, _: &str) -> Result<Vec<f32>> {
        Ok(vec![1.0, 0.0])
    }
}

fn store() -> Store {
    let mut store = Store::open_in_memory_test_ns().unwrap();
    store.search_config_mut().keyword = true;
    store.set_embedding_provider(Arc::new(Flat));
    store.embedding_config_mut().auto_embed = true;
    store.initialize_lexical_index().unwrap();
    while !store.backfill_lexical_batch(100).unwrap().complete {}
    store
        .load_ontology(
            "hosting",
            "@prefix ex: <https://example.org/> .\n\
             @prefix owl: <http://www.w3.org/2002/07/owl#> .\n\
             @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
             ex:usesHost a owl:ObjectProperty ; rdfs:range ex:Host .",
            "2026-12-01T00:00:00Z",
        )
        .unwrap();
    store
}

fn write(store: &mut Store, day: u8, turtle: &str) {
    let turtle = format!(
        "@prefix ex: <https://example.org/> .\n\
         @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n{turtle}"
    );
    crate::rdf::ingest_rdf(
        store,
        turtle.as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        &format!("2026-12-{day:02}T00:00:00Z"),
        None,
        None,
    )
    .unwrap();
}

fn assert_texts(store: &Store) {
    let id = store.lookup(NODE).unwrap().unwrap();
    let document: Option<String> = store
        .conn
        .query_row(
            "SELECT max(description) FROM lexical_fts WHERE rowid IN \
             (SELECT -fact_id FROM entity_lexical_documents WHERE entity_id=?1)",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    let vector = store.vector_store().current_embedding_text(id).unwrap();
    for (name, text) in [("keyword", document), ("vector", vector)] {
        let text = text.unwrap_or_else(|| panic!("no current {name} text"));
        for wanted in WANTED {
            assert!(text.contains(wanted), "{name}: {text}");
        }
    }
}

#[test]
fn an_inferred_type_refreshes_the_target_text() {
    let mut store = store();
    write(&mut store, 2, "ex:n1 rdfs:label \"alpha\" .");
    write(
        &mut store,
        3,
        "ex:n1 rdfs:comment \"Keeps the backup copies\" .",
    );
    write(&mut store, 4, "ex:job ex:usesHost ex:n1 .");
    assert_texts(&store);
}

#[test]
fn sending_one_unchanged_fact_again_repairs_the_text() {
    let mut store = store();
    write(
        &mut store,
        2,
        "ex:n1 a ex:Host ; rdfs:label \"alpha\" ; rdfs:comment \"Keeps the backup copies\" .",
    );
    let id = store.lookup(NODE).unwrap().unwrap();
    // The state that the missing refresh left behind.
    store
        .conn
        .execute_batch(&format!(
            "DELETE FROM lexical_fts WHERE rowid IN
                 (SELECT -fact_id FROM entity_lexical_documents WHERE entity_id={id});
             DELETE FROM entity_lexical_documents WHERE entity_id={id};
             DELETE FROM vectors WHERE entity_id={id};"
        ))
        .unwrap();
    write(&mut store, 3, "ex:n1 rdfs:label \"alpha\" .");
    assert_texts(&store);
}

#[test]
fn an_inferred_type_does_not_strand_queued_vectors() {
    let mut store = store();
    store.set_defer_auto_embed(true);
    write(
        &mut store,
        2,
        "ex:n1 rdfs:label \"alpha\" ; rdfs:comment \"Keeps the backup copies\" .",
    );
    let first = store.take_deferred_embed().unwrap();
    // This write commits while the first vector is computed off the lock.
    write(&mut store, 3, "ex:job ex:usesHost ex:n1 .");
    let second = store.take_deferred_embed().unwrap();
    for work in [first, second] {
        let vectors = Flat.embed_batch(&work.texts()).unwrap();
        store.apply_deferred_embed(&work, &vectors).unwrap();
    }
    assert_texts(&store);
}
