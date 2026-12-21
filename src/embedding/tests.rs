//! Tests for auto-embedding: provider wiring, entity text, deferred embed.

use super::*;
use crate::rdf::ingest_rdf;
use crate::vector::KnowledgeVectorStore;

/// Dummy embedding provider for tests — returns a deterministic
/// embedding based on text length.
struct DummyProvider;

impl EmbeddingProvider for DummyProvider {
    fn embed_text(&self, text: &str) -> Result<Vec<f32>> {
        let seed = text.len() as f32;
        Ok((0..8).map(|i| (seed + i as f32 * 0.1).sin()).collect())
    }

    fn dimension(&self) -> usize {
        8
    }
}

#[test]
fn build_text_with_label_and_comment() {
    let mut store = Store::open_in_memory().unwrap();
    let turtle = r#"
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix ex: <http://example.org/> .

ex:alice a ex:Person ;
rdfs:label "Alice" ;
rdfs:comment "A software engineer" ;
ex:age "30" .
"#;
    let (_, _) = ingest_rdf(
        &mut store,
        turtle.as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-01-01",
        None,
        None,
    )
    .unwrap();

    let alice_id = store.lookup("http://example.org/alice").unwrap().unwrap();
    let text = build_entity_text(&store, alice_id).unwrap();

    assert!(text.starts_with("Alice"));
    assert!(text.contains("A software engineer"));
    assert!(text.contains("type: Person"));
    assert!(text.contains("30"));
}

#[test]
fn build_text_empty_for_unknown_entity() {
    let store = Store::open_in_memory().unwrap();
    let text = build_entity_text(&store, 99999).unwrap();
    assert!(text.is_empty());
}

#[test]
fn auto_embed_on_write() {
    let mut store = Store::open_in_memory().unwrap();
    store.set_embedding_provider(Arc::new(DummyProvider));
    store.embedding_config_mut().auto_embed = true;

    let turtle = r#"
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix ex: <http://example.org/> .

ex:alice rdfs:label "Alice" .
ex:bob rdfs:label "Bob" .
"#;
    let (_, count) = ingest_rdf(
        &mut store,
        turtle.as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-01-01",
        None,
        None,
    )
    .unwrap();
    assert_eq!(count, 2);

    // Both entities should have embeddings.
    assert_eq!(store.vector_count().unwrap(), 2);
}

#[test]
fn deferred_embed_collects_under_lock_and_applies_after() {
    // The deferred-embed server flow: with deferral on, a write COLLECTS embed
    // work instead of running the (multi-second, in production) embed
    // inline; the caller embeds outside the lock and applies. End state
    // must equal the inline path's.
    let mut store = Store::open_in_memory().unwrap();
    store.set_embedding_provider(Arc::new(DummyProvider));
    store.embedding_config_mut().auto_embed = true;
    store.set_defer_auto_embed(true);

    let turtle = r#"
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix ex: <http://example.org/> .

ex:alice rdfs:label "Alice" .
ex:bob rdfs:label "Bob" .
"#;
    ingest_rdf(
        &mut store,
        turtle.as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-01-01",
        None,
        None,
    )
    .unwrap();

    // Phase 1 done: nothing embedded yet, work is pending.
    assert_eq!(
        store.vector_count().unwrap(),
        0,
        "deferral must not embed under the write"
    );
    let work = store
        .take_deferred_embed()
        .expect("a write touching embeddable entities must queue work");
    assert!(store.take_deferred_embed().is_none(), "take drains");
    assert_eq!(work.texts().len(), 2);

    // Phase 2 (lock-free in the server) + phase 3.
    let provider: Arc<dyn EmbeddingProvider> = Arc::new(DummyProvider);
    let embeddings = provider.embed_batch(&work.texts()).unwrap();
    let written = store.apply_deferred_embed(&work, &embeddings).unwrap();
    assert_eq!(written, 2);
    assert_eq!(store.vector_count().unwrap(), 2);

    // Same end state as the inline path (DummyProvider is deterministic
    // on text, so equal text => equal vector).
    let results = store.vector_search(&[0.0f32; 8], 10, None).unwrap();
    let texts: Vec<&str> = results.iter().map(|r| r.text.as_str()).collect();
    assert!(
        texts.contains(&"Alice") && texts.contains(&"Bob"),
        "{texts:?}"
    );
}

#[test]
fn deferred_apply_skips_entities_changed_in_the_window() {
    // The unlocked window means another transaction can touch the same
    // entity between collect and apply. Applying the STALE vector anyway
    // would regress the embedding to pre-update text; it must be skipped
    // (the later writer's own work owns the entity).
    let mut store = Store::open_in_memory().unwrap();
    store.set_embedding_provider(Arc::new(DummyProvider));
    store.embedding_config_mut().auto_embed = true;
    store.set_defer_auto_embed(true);

    let t1 = r#"
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix ex: <http://example.org/> .

ex:alice rdfs:label "Alice" .
"#;
    ingest_rdf(
        &mut store,
        t1.as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-01-01",
        None,
        None,
    )
    .unwrap();
    let work1 = store.take_deferred_embed().unwrap();

    // A second write updates the entity before work1 is applied.
    let t2 = r#"
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix ex: <http://example.org/> .

ex:alice rdfs:label "Alice the Great" .
"#;
    ingest_rdf(
        &mut store,
        t2.as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-02-01",
        None,
        None,
    )
    .unwrap();
    let work2 = store.take_deferred_embed().unwrap();

    let provider: Arc<dyn EmbeddingProvider> = Arc::new(DummyProvider);

    // The CURRENT writer's work applies...
    let emb2 = provider.embed_batch(&work2.texts()).unwrap();
    assert_eq!(store.apply_deferred_embed(&work2, &emb2).unwrap(), 1);

    // ...and the stale one is skipped, leaving the current embedding.
    let emb1 = provider.embed_batch(&work1.texts()).unwrap();
    assert_eq!(
        store.apply_deferred_embed(&work1, &emb1).unwrap(),
        0,
        "stale work must not overwrite a newer embedding"
    );
    let results = store.vector_search(&[0.0f32; 8], 10, None).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].text, "Alice the Great");
    assert_vector_metrics(1, 0, 0, 0);
}

#[test]
fn auto_embed_explicitly_disabled() {
    let mut store = Store::open_in_memory().unwrap();
    store.set_embedding_provider(Arc::new(DummyProvider));
    // Explicit opt-out must remain effective with a configured provider.
    store.embedding_config_mut().auto_embed = false;

    let turtle = r#"
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix ex: <http://example.org/> .

ex:alice rdfs:label "Alice" .
"#;
    ingest_rdf(
        &mut store,
        turtle.as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-01-01",
        None,
        None,
    )
    .unwrap();

    assert_eq!(store.vector_count().unwrap(), 0);
}

#[test]
fn retract_and_reassert_updates_embedding() {
    let mut store = Store::open_in_memory().unwrap();
    store.set_embedding_provider(Arc::new(DummyProvider));
    store.embedding_config_mut().auto_embed = true;

    // Assert initial fact.
    let turtle = r#"
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix ex: <http://example.org/> .

ex:alice rdfs:label "Alice" .
"#;
    ingest_rdf(
        &mut store,
        turtle.as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-01-01",
        None,
        None,
    )
    .unwrap();

    let alice_id = store.lookup("http://example.org/alice").unwrap().unwrap();

    // Verify initial embedding exists.
    let results = store.vector_search(&[0.0f32; 8], 10, None).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].text, "Alice");

    // Retract alice.
    store
        .retract_entity(alice_id, None, "2026-02-01", None)
        .unwrap();

    // Old embedding should be closed, no current embeddings.
    assert_eq!(store.vector_count().unwrap(), 0);

    // Reassert with new label.
    let turtle2 = r#"
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix ex: <http://example.org/> .

ex:alice rdfs:label "Alice the Great" .
"#;
    ingest_rdf(
        &mut store,
        turtle2.as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-03-01",
        None,
        None,
    )
    .unwrap();

    // New embedding should exist with updated text.
    let results = store.vector_search(&[0.0f32; 8], 10, None).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].text, "Alice the Great");

    // Time-travel: old embedding should be visible at Jan.
    let results = store
        .vector_search(&[0.0f32; 8], 10, Some("2026-01-15"))
        .unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].text, "Alice");
}

#[test]
fn episode_batch_embeds() {
    use crate::episode::{Edge, Episode, Node, ingest_episode};

    let mut store = Store::open_in_memory().unwrap();
    store.set_embedding_provider(Arc::new(DummyProvider));
    store.embedding_config_mut().auto_embed = true;

    let ep = Episode {
        name: "test-ep".into(),
        episode_body: Some("A test episode".into()),
        source: Some("test".into()),
        group_id: None,
        replace_snapshot: false,
        nodes: vec![
            Node {
                name: "Foo".into(),
                iri: None,
                node_type: Some("Service".into()),
                description: Some("The foo service".into()),
                properties: None,
                distinct_from: Vec::new(),
            },
            Node {
                name: "Bar".into(),
                iri: None,
                node_type: Some("Service".into()),
                description: Some("The bar service".into()),
                properties: None,
                distinct_from: Vec::new(),
            },
        ],
        edges: vec![Edge {
            source: "Foo".into(),
            target: "Bar".into(),
            relation: "dependsOn".into(),
            confidence: None,
        }],
        graph: None,
        shapes: None,
    };

    let (_, count) =
        ingest_episode(&mut store, &ep, "2026-01-01", namespace::DEFAULT_BASE_NS).unwrap();
    assert!(count > 0);

    // All nodes + episode entity should have embeddings.
    let vec_count = store.vector_count().unwrap();
    assert!(
        vec_count >= 2,
        "expected at least 2 embeddings, got {vec_count}"
    );
}

#[test]
fn auto_embed_skipped_with_delegate() {
    use crate::vector::VectorMatch;
    use crate::vector_delegate::VectorSearchDelegate;

    struct EmptyDelegate;
    impl VectorSearchDelegate for EmptyDelegate {
        fn vector_search(
            &self,
            _q: &[f32],
            _l: usize,
            _v: Option<&str>,
        ) -> crate::error::Result<Vec<VectorMatch>> {
            Ok(vec![])
        }
        fn vector_count(&self) -> crate::error::Result<usize> {
            Ok(0)
        }
    }

    let mut store = Store::open_in_memory().unwrap();
    store.set_embedding_provider(Arc::new(DummyProvider));
    store.embedding_config_mut().auto_embed = true;
    store.set_vector_search_delegate(Arc::new(EmptyDelegate));

    let turtle = r#"
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix ex: <http://example.org/> .

ex:alice rdfs:label "Alice" .
"#;
    ingest_rdf(
        &mut store,
        turtle.as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-01-01",
        None,
        None,
    )
    .unwrap();

    // Auto-embed should be skipped — local vectors table stays empty.
    let local_count: i64 = store
        .conn
        .query_row("SELECT COUNT(*) FROM vectors", [], |row| row.get(0))
        .unwrap();
    assert_eq!(local_count, 0, "auto-embed should be skipped with delegate");
}

#[test]
fn touched_entity_ids_deduplicates() {
    let datums = vec![
        Datum {
            entity: 1,
            attribute: 10,
            value: Value::Str("a".into()),
            valid_from: "t".into(),
            valid_to: None,
            op: Op::Assert,
        },
        Datum {
            entity: 2,
            attribute: 10,
            value: Value::Str("b".into()),
            valid_from: "t".into(),
            valid_to: None,
            op: Op::Assert,
        },
        Datum {
            entity: 1,
            attribute: 11,
            value: Value::Str("c".into()),
            valid_from: "t".into(),
            valid_to: None,
            op: Op::Assert,
        },
    ];
    let ids = touched_entity_ids(&datums);
    assert_eq!(ids, vec![1, 2]);
}

/// hq-xqc: updating an entity's label via a plain assert (no explicit
/// retract) must re-embed it with the new text, and exactly one current
/// embedding should remain.
#[test]
fn plain_label_update_reembeds() {
    let mut store = Store::open_in_memory().unwrap();
    store.set_embedding_provider(Arc::new(DummyProvider));
    store.embedding_config_mut().auto_embed = true;

    let assert_label = |store: &mut Store, label: &str, ts: &str| {
        let ttl = format!(
            "@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
             @prefix ex: <http://example.org/> .\n\
             ex:alice rdfs:label \"{label}\" .\n"
        );
        ingest_rdf(
            store,
            ttl.as_bytes(),
            oxrdfio::RdfFormat::Turtle,
            None,
            ts,
            None,
            None,
        )
        .unwrap();
    };

    assert_label(&mut store, "Alice", "2026-01-01");
    // Plain assert of a new label value — the old value is not retracted.
    assert_label(&mut store, "Alicia", "2026-02-01");

    let results = store.vector_search(&[0.0f32; 8], 10, None).unwrap();
    assert_eq!(results.len(), 1, "exactly one current embedding");
    assert_eq!(results[0].text, "Alicia", "embedding tracks the new label");
}

/// hq-xqc: the same for rdfs:comment, and verified at the text-builder level
/// so it does not depend on row order among multiple active values.
#[test]
fn plain_comment_update_reembeds() {
    let mut store = Store::open_in_memory().unwrap();
    store.set_embedding_provider(Arc::new(DummyProvider));
    store.embedding_config_mut().auto_embed = true;

    let assert_comment = |store: &mut Store, comment: &str, ts: &str| {
        let ttl = format!(
            "@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
             @prefix ex: <http://example.org/> .\n\
             ex:bob rdfs:label \"Bob\" ;\n    rdfs:comment \"{comment}\" .\n"
        );
        ingest_rdf(
            store,
            ttl.as_bytes(),
            oxrdfio::RdfFormat::Turtle,
            None,
            ts,
            None,
            None,
        )
        .unwrap();
    };

    assert_comment(&mut store, "first note", "2026-01-01");
    assert_comment(&mut store, "second note", "2026-02-01");

    let bob = store.lookup("http://example.org/bob").unwrap().unwrap();
    let text = build_entity_text(&store, bob).unwrap();
    assert!(
        text.contains("second note"),
        "embedding text should include the newest comment, got: {text}"
    );
    assert!(
        !text.contains("first note"),
        "stale comment must not appear, got: {text}"
    );

    let results = store.vector_search(&[0.0f32; 8], 10, None).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].text, text);
}

/// Knot one producer snapshot, then drain and apply the deferred embed the
/// server would run after it. Returns the texts that were queued for ONNX.
fn republish_and_drain(store: &mut Store, turtle: &str, timestamp: &str) -> Vec<String> {
    crate::mcp::knot::tool_knot(
        store,
        &serde_json::json!({
            "turtle": turtle, "timestamp": timestamp,
            "replace_snapshot": true, "snapshot": "bobbin-chunks:r"
        }),
    )
    .unwrap();
    let Some(work) = store.take_deferred_embed() else {
        return Vec::new();
    };
    let texts: Vec<String> = work.texts().iter().map(|t| (*t).to_string()).collect();
    let provider: Arc<dyn EmbeddingProvider> = Arc::new(DummyProvider);
    let embeddings = provider.embed_batch(&work.texts()).unwrap();
    store.apply_deferred_embed(&work, &embeddings).unwrap();
    texts
}

#[test]
fn snapshot_republish_embeds_only_changed_or_unembedded_entities() {
    // aegis-tvlxr4: a producer snapshot replace hands the embed hook EVERY
    // assertion in the snapshot, unchanged ones included, so a daily
    // republication that changed 82 of 28,337 chunks re-embedded all 28,337.
    // That ONNX drain outlived the producer's promote deadline and grew the
    // server into its planned-recycle bound. An entity whose current vector
    // was built from byte-identical text must not be embedded again.
    let mut store = Store::open_in_memory().unwrap();
    store.set_embedding_provider(Arc::new(DummyProvider));
    store.embedding_config_mut().auto_embed = true;
    store.set_defer_auto_embed(true);
    let label = "http://www.w3.org/2000/01/rdf-schema#label";
    let snapshot = |b: &str| {
        format!(
            "<http://ex/a> <{label}> \"alpha\" .\n<http://ex/b> <{label}> \"{b}\" .\n<http://ex/c> <{label}> \"gamma\" .\n"
        )
    };

    let first = republish_and_drain(&mut store, &snapshot("beta"), "2026-09-29T07:00:00Z");
    assert_eq!(
        first.len(),
        3,
        "a new snapshot embeds every entity: {first:?}"
    );
    assert_eq!(store.vector_count().unwrap(), 3);

    // Byte-identical republish: nothing to embed, and no vector is retired.
    let same = republish_and_drain(&mut store, &snapshot("beta"), "2026-09-29T07:05:00Z");
    assert!(same.is_empty(), "unchanged snapshot re-embedded {same:?}");
    assert_eq!(store.vector_count().unwrap(), 3);

    // One changed entity: only it is embedded.
    let one = republish_and_drain(&mut store, &snapshot("BETA"), "2026-09-29T07:10:00Z");
    assert_eq!(one, vec!["BETA".to_string()]);
    assert_eq!(store.vector_count().unwrap(), 3);

    // An entity left without a current vector (a restart between retiring
    // the old vector and writing the new one) is healed by the next
    // republish even though its facts did not change.
    let c = store.lookup("http://ex/c").unwrap().unwrap();
    store.close_embedding(c, "2026-09-29T07:11:00Z").unwrap();
    assert_eq!(store.vector_count().unwrap(), 2);
    let healed = republish_and_drain(&mut store, &snapshot("BETA"), "2026-09-29T07:15:00Z");
    assert_eq!(healed, vec!["gamma".to_string()]);
    assert_vector_metrics(3, 1, 1, 0);
    assert_eq!(store.vector_count().unwrap(), 3);
}

fn ingest_named(store: &mut Store, graph_iri: &str, turtle: &str) {
    let graph = store.overlay_create(graph_iri, 0).unwrap();
    crate::rdf::ingest_rdf_to_graph(
        store,
        turtle.as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-01-01",
        None,
        None,
        graph,
    )
    .unwrap();
}

#[test]
fn named_graph_only_entity_gets_embedding_text() {
    // aegis-rcz5ib.10: an entity that exists only in a named graph used to
    // build EMPTY text and was never embedded, so search could not reach it.
    let mut store = Store::open_in_memory().unwrap();
    ingest_named(
        &mut store,
        "urn:test:graph:knowledge",
        r#"<https://example.org/issues/5877> <http://www.w3.org/2000/01/rdf-schema#label> "beads#5877: Proposal: Memory Beads" ."#,
    );
    let id = store
        .lookup("https://example.org/issues/5877")
        .unwrap()
        .unwrap();
    store.search_config_mut().named_graphs = false;
    assert_eq!(
        build_entity_text(&store, id).unwrap(),
        "",
        "an operator opt-out prevents an automatic named-corpus drain"
    );
    assert_eq!(
        super::build_entity_text_for_graph_backfill(&store, id).unwrap(),
        "beads#5877: Proposal: Memory Beads"
    );
    store.search_config_mut().named_graphs = true;
    assert_eq!(
        build_entity_text(&store, id).unwrap(),
        "beads#5877: Proposal: Memory Beads"
    );
}

#[test]
fn root_text_ignores_the_entitys_named_graph_facts() {
    // ROOT facts define the text of any entity that has them, so adding a
    // named-graph fallback cannot move an existing ROOT vector.
    let mut store = Store::open_in_memory().unwrap();
    store.search_config_mut().named_graphs = true;
    ingest_rdf(
        &mut store,
        r#"<http://example.org/alice> <http://www.w3.org/2000/01/rdf-schema#label> "Alice" ."#
            .as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-01-01",
        None,
        None,
    )
    .unwrap();
    ingest_named(
        &mut store,
        "urn:test:graph:other",
        r#"<http://example.org/alice> <http://www.w3.org/2000/01/rdf-schema#comment> "graph-only note" ."#,
    );
    let id = store.lookup("http://example.org/alice").unwrap().unwrap();
    assert_eq!(build_entity_text(&store, id).unwrap(), "Alice");
}

// ---- aegis-jio5.2: [embedding] exclude_predicates -------------------------
//
// The write-lane probe sets a fresh "probe-<ns>" literal every 30 s. Every
// literal feeds the embedding text, so each write made new text and a new
// vector: 176,624 superseded vectors for one marker entity in production.

const PROBE_ENTITY: &str = "http://example.org/probe-marker";
const PROBE_PREDICATE: &str = "http://example.org/v/writeProbeMarker";
const OTHER_PREDICATE: &str = "http://example.org/v/note";

/// Every vector row, current AND superseded. `vector_count` sees only
/// current rows, and a superseded row is exactly what this leak adds.
fn all_vector_rows(store: &Store) -> i64 {
    store
        .conn
        .query_row("SELECT count(*) FROM vectors", [], |r| r.get(0))
        .unwrap()
}

fn drain(store: &mut Store) {
    if let Some(work) = store.take_deferred_embed() {
        let embeddings: Vec<Vec<f32>> = work
            .texts()
            .iter()
            .map(|t| DummyProvider.embed_text(t).unwrap())
            .collect();
        store.apply_deferred_embed(&work, &embeddings).unwrap();
    }
}

/// A labelled marker entity, then `writes` probe writes through `set_triple`
/// (the store call behind /set), each with a NEW value. Returns all rows.
fn probe_rows(store: &mut Store, predicate: &str, writes: usize) -> i64 {
    let ttl = format!(
        "@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
         <{PROBE_ENTITY}> rdfs:label \"write lane probe marker\" .\n"
    );
    ingest_rdf(
        store,
        ttl.as_bytes(),
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-01-01",
        None,
        None,
    )
    .unwrap();
    drain(store);
    let entity = store.lookup(PROBE_ENTITY).unwrap().unwrap();
    let pred = store.intern(predicate).unwrap();
    for i in 0..writes {
        let ts = format!("2026-01-02T00:00:{i:02}Z");
        let (_, _, asserted) = store
            .set_triple(
                entity,
                pred,
                Value::Str(format!("probe-{i}")),
                &ts,
                None,
                true,
                None,
            )
            .unwrap();
        assert_eq!(asserted, 1, "each probe write must really write");
        drain(store);
    }
    all_vector_rows(store)
}

fn probe_store(deferred: bool, exclude: &[&str]) -> Store {
    let mut store = Store::open_in_memory().unwrap();
    store.set_embedding_provider(Arc::new(DummyProvider));
    store.embedding_config_mut().auto_embed = true;
    store.embedding_config_mut().exclude_predicates =
        exclude.iter().map(|s| (*s).to_string()).collect();
    store.set_defer_auto_embed(deferred);
    store
}

#[test]
fn control_changing_probe_literal_adds_a_vector_per_write() {
    // The defect, reproduced: without the exclusion every probe write adds a
    // row. This is the positive control for the two tests below.
    let mut store = probe_store(false, &[]);
    assert_eq!(probe_rows(&mut store, PROBE_PREDICATE, 5), 1 + 5);
}

#[test]
fn excluded_probe_literal_adds_no_vector_inline() {
    let mut store = probe_store(false, &[PROBE_PREDICATE]);
    assert_eq!(
        probe_rows(&mut store, PROBE_PREDICATE, 5),
        1,
        "only the label's vector"
    );
    assert_eq!(store.vector_count().unwrap(), 1, "and it is still current");
}

#[test]
fn excluded_probe_literal_adds_no_vector_deferred() {
    // The server path. The deferred apply REBUILDS the text and skips any vector
    // whose text no longer matches; an exclusion applied on one side only would
    // make every vector "stale" and leave the entity with NO embedding.
    let mut store = probe_store(true, &[PROBE_PREDICATE]);
    assert_eq!(
        probe_rows(&mut store, PROBE_PREDICATE, 5),
        1,
        "only the label's vector"
    );
    assert_eq!(
        store.vector_count().unwrap(),
        1,
        "the entity keeps a current vector"
    );
    let entity = store.lookup(PROBE_ENTITY).unwrap().unwrap();
    assert_eq!(
        build_entity_text(&store, entity).unwrap(),
        "write lane probe marker"
    );
}

#[test]
fn a_non_excluded_literal_still_reembeds_once_per_change() {
    let mut store = probe_store(false, &[PROBE_PREDICATE]);
    assert_eq!(probe_rows(&mut store, OTHER_PREDICATE, 3), 1 + 3);
}

#[test]
fn exclude_predicates_reaches_the_store_from_the_config_file() {
    // Through the deployment path: config text -> ConfigFile -> the same
    // configure_provider call the server and CLI make. A test that sets the
    // store field directly could pass with the config key unreachable.
    let toml_str = format!(
        "[quipu]\nstore_path = \"/data/quipu.db\"\n\n[quipu.embedding]\nexclude_predicates = [\"{PROBE_PREDICATE}\"]\n"
    );
    let file: crate::config_load::ConfigFile = toml::from_str(&toml_str).unwrap();
    let mut store = Store::open_in_memory().unwrap();
    crate::embedding_runtime::configure_provider(&mut store, &file.quipu.embedding).unwrap();
    store.set_embedding_provider(Arc::new(DummyProvider));
    assert_eq!(
        store.embedding_config().exclude_predicates,
        vec![PROBE_PREDICATE.to_string()]
    );
    assert_eq!(probe_rows(&mut store, PROBE_PREDICATE, 3), 1);
    assert!(
        crate::EmbeddingConfig::default()
            .exclude_predicates
            .is_empty(),
        "default is unchanged behaviour"
    );
}

#[test]
fn comment_cohort_is_order_independent_and_new_transaction_replaces_it() {
    let mut store = Store::open_in_memory().unwrap();
    let ingest = |store: &mut Store, comments: &str, at: &str| {
        let ttl = format!(
            "@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> . \
             <urn:cohort> rdfs:label \"Fixture\" ; rdfs:comment {comments} ."
        );
        ingest_rdf(
            store,
            ttl.as_bytes(),
            oxrdfio::RdfFormat::Turtle,
            None,
            at,
            None,
            None,
        )
        .unwrap();
    };
    ingest(
        &mut store,
        "\"zulu service\", \"alpha container\"",
        "2026-01-01",
    );
    let id = store.lookup("urn:cohort").unwrap().unwrap();
    let mut facts = store.entity_facts(id).unwrap();
    let expected = "Fixture. alpha container. zulu service";
    assert_eq!(
        text_from_facts(&store, &facts, Some(crate::schema::ROOT_GRAPH)).unwrap(),
        expected
    );
    facts.reverse();
    assert_eq!(
        text_from_facts(&store, &facts, Some(crate::schema::ROOT_GRAPH)).unwrap(),
        expected
    );
    // Duplicate input facts cannot repeat corroboration or change text bytes.
    facts.extend(facts.clone());
    assert_eq!(
        text_from_facts(&store, &facts, Some(crate::schema::ROOT_GRAPH)).unwrap(),
        expected
    );
    ingest(
        &mut store,
        "\"delta replacement\", \"beta replacement\"",
        "2026-02-01",
    );
    assert_eq!(
        build_entity_text(&store, id).unwrap(),
        "Fixture. beta replacement. delta replacement"
    );
    // The prior comments remain asserted, but cannot re-enter current text.
    assert_eq!(store.entity_facts(id).unwrap().len(), 5);
    store.embedding_config_mut().exclude_predicates = vec![format!("{}comment", namespace::RDFS)];
    assert_eq!(build_entity_text(&store, id).unwrap(), "Fixture");
}

/// aegis-jio5.3 acceptance, counted in ALL vector rows (current and
/// superseded): `vector_count` alone cannot see the leak, because a write that
/// closes a vector and inserts an identical one leaves the current count
/// unchanged while adding a superseded row. Through `set_triple` (the /set
/// write path): a write that leaves the embedded text byte-identical adds no
/// row; a write that changes it adds exactly one.
fn unchanged_text_write_adds_no_row(deferred: bool) {
    let mut store = probe_store(deferred, &[]);
    let rows = probe_rows(&mut store, OTHER_PREDICATE, 0);
    assert_eq!(rows, 1, "the marker's label vector");
    let entity = store.lookup(PROBE_ENTITY).unwrap().unwrap();
    let text_before = build_entity_text(&store, entity).unwrap();

    // A Ref-valued fact is not embedded text: the entity is touched, its text
    // is byte-identical, so no vector may be written or superseded.
    let links = store.intern("http://example.org/v/linksTo").unwrap();
    for i in 0..5 {
        let target = store.intern(&format!("http://example.org/t{i}")).unwrap();
        let ts = format!("2026-01-03T00:00:{i:02}Z");
        let (_, _, asserted) = store
            .set_triple(entity, links, Value::Ref(target), &ts, None, true, None)
            .unwrap();
        assert_eq!(asserted, 1, "each write must really write");
        drain(&mut store);
        assert_eq!(build_entity_text(&store, entity).unwrap(), text_before);
        assert_eq!(all_vector_rows(&store), 1, "unchanged-text write {i}");
    }
    assert_eq!(store.vector_count().unwrap(), 1, "still current");
    assert_vector_metrics(1, 0, 0, 0);

    // A changed label: exactly one new row, and the old one superseded.
    let label = store
        .intern("http://www.w3.org/2000/01/rdf-schema#label")
        .unwrap();
    store
        .set_triple(
            entity,
            label,
            Value::Str("renamed marker".into()),
            "2026-01-04T00:00:00Z",
            None,
            true,
            None,
        )
        .unwrap();
    drain(&mut store);
    assert_eq!(all_vector_rows(&store), 2, "changed text adds exactly one");
    assert_eq!(store.vector_count().unwrap(), 1, "one current vector");
    assert_vector_metrics(1, 1, 0, 0);
}

#[test]
fn unchanged_text_write_adds_no_vector_row_inline() {
    unchanged_text_write_adds_no_row(false);
}

#[test]
fn unchanged_text_write_adds_no_vector_row_deferred() {
    unchanged_text_write_adds_no_row(true);
}

fn assert_vector_metrics(first: u64, changed: u64, unchanged: u64, unknown: u64) {
    let body = crate::metrics::vector_writes::LOCAL.with(|m| m.render(0, 0, 0, None));
    let samples: Vec<_> = body
        .lines()
        .filter(|line| {
            line.starts_with("quipu_vector_first_inserts_total")
                || line.starts_with("quipu_vector_replacements_total")
        })
        .collect();
    assert_eq!(
        samples,
        [
            format!("quipu_vector_first_inserts_total {first}"),
            format!("quipu_vector_replacements_total{{input=\"changed\"}} {changed}"),
            format!("quipu_vector_replacements_total{{input=\"unchanged\"}} {unchanged}"),
            format!("quipu_vector_replacements_total{{input=\"unknown\"}} {unknown}"),
        ]
    );
    for name in [
        "quipu_vector_first_inserts_total",
        "quipu_vector_replacements_total",
    ] {
        assert!(body.contains(&format!("# TYPE {name} counter\n")));
        assert!(body.contains(&format!("# HELP {name} ")));
    }
}

#[test]
fn vector_metrics_follow_deferred_commit_and_ignore_rollback() {
    let mut store = probe_store(true, &[]);
    let ttl = b"<http://ex/a> <http://www.w3.org/2000/01/rdf-schema#label> \"Alpha\" .
                <http://ex/b> <http://www.w3.org/2000/01/rdf-schema#label> \"Beta\" .";
    ingest_rdf(
        &mut store,
        &ttl[..],
        oxrdfio::RdfFormat::Turtle,
        None,
        "2026-03-01",
        None,
        None,
    )
    .unwrap();
    let work = store.take_deferred_embed().unwrap();
    let vectors = DummyProvider.embed_batch(&work.texts()).unwrap();
    assert_eq!(vectors.len(), 2);
    store
        .conn
        .execute_batch(
            "CREATE TEMP TRIGGER fail_second BEFORE INSERT ON vectors
        WHEN EXISTS(SELECT 1 FROM vectors) BEGIN SELECT RAISE(ABORT, 'fixture'); END",
        )
        .unwrap();
    assert!(store.apply_deferred_embed(&work, &vectors).is_err());
    assert_eq!(all_vector_rows(&store), 0);
    assert_vector_metrics(0, 0, 0, 0);
    store
        .conn
        .execute_batch("DROP TRIGGER fail_second; SAVEPOINT outer_write")
        .unwrap();
    assert_eq!(store.apply_deferred_embed(&work, &vectors).unwrap(), 2);
    store
        .conn
        .execute_batch("ROLLBACK TO outer_write; RELEASE outer_write")
        .unwrap();
    assert_vector_metrics(0, 0, 0, 0);
    assert_eq!(store.apply_deferred_embed(&work, &vectors).unwrap(), 2);
    assert_vector_metrics(2, 0, 0, 0);
    // An existing row with no usable input cannot prove a text change.
    store
        .conn
        .execute(
            "UPDATE vectors SET text='' WHERE entity_id=?1",
            [work.items[0].0],
        )
        .unwrap();
    assert_eq!(store.apply_deferred_embed(&work, &vectors).unwrap(), 2);
    assert_vector_metrics(2, 0, 1, 1);
}
