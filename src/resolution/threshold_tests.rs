//! Resolution asks the vector search for scores at or above its threshold.
//! Its answers must equal those of the search it used before: the top
//! `top_k * 3` matches with their text, filtered by the threshold afterwards.
use std::sync::Arc;

use super::*;
use crate::embedding::EmbeddingProvider;
use crate::types::Value;
use crate::vector::{KnowledgeVectorStore, VectorMatch};

const DIMS: usize = 8;
const MOVED: &str = "urn:moved";
const NAMES: [&str; 3] = ["Harbor", "Beacon", "nothing like it"];

/// `axis` plus a share of the next one: its cosine to `axis` falls with it.
fn vector(axis: usize, lean: f32) -> Vec<f32> {
    let mut v = vec![0.0; DIMS];
    v[axis] = 1.0;
    v[axis + 1] = lean;
    v
}

struct Provider(usize);

impl EmbeddingProvider for Provider {
    fn embed_text(&self, text: &str) -> Result<Vec<f32>> {
        let axis = NAMES.iter().position(|n| text.starts_with(n)).unwrap() * 2;
        let mut v = vector(axis, 0.0);
        v.resize(self.0, 0.0);
        Ok(v)
    }
    fn dimension(&self) -> usize {
        self.0
    }
}

/// `near` entities around "Harbor", every fifth an exact tie at score 1, and
/// some around "Beacon". A third live only in a graph that moved.
fn store(near: usize) -> Store {
    let mut store = without_provider(near);
    store.set_embedding_provider(Arc::new(Provider(DIMS)));
    store
}

fn without_provider(near: usize) -> Store {
    let store = Store::open_in_memory().unwrap();
    store.conn.execute_batch("BEGIN").unwrap();
    store
        .conn
        .execute(
            "INSERT OR IGNORE INTO transactions(id, timestamp) VALUES (1, '2026-01-01')",
            [],
        )
        .unwrap();
    let label = store.intern(&format!("{}label", namespace::RDFS)).unwrap();
    let moved = store.intern(MOVED).unwrap();
    for n in 0..near + 40 {
        // Interned out of IRI order, so ties are ordered by neither id.
        let id = store
            .intern(&format!("urn:e:{:05}", (n * 7919) % 100_003))
            .unwrap();
        let v = if n >= near {
            vector(2, (n - near) as f32 / 30.0)
        } else if n % 5 == 0 {
            vector(0, 0.0)
        } else {
            // Cosines from 1 down to 0.89, with repeats.
            vector(0, (n % 400) as f32 / 800.0)
        };
        store
            .embed_entity(id, &format!("text {n}"), &v, "2026-01-01")
            .unwrap();
        let name = match n % 50 {
            0 => "Harbor".to_owned(),
            1 => format!("Harbour {n}"),
            _ => format!("entity {n}"),
        };
        store
            .conn
            .execute(
                "INSERT INTO facts(e, a, v, g, tx, valid_from) \
                 VALUES (?1, ?2, ?3, ?4, 1, '2026-01-01')",
                rusqlite::params![
                    id,
                    label,
                    Value::Str(name).to_bytes(),
                    if n % 3 == 0 { moved } else { 0 }
                ],
            )
            .unwrap();
    }
    store.conn.execute_batch("COMMIT").unwrap();
    store
}

fn reaching(matches: &[VectorMatch], threshold: f64) -> Vec<(i64, f64)> {
    matches
        .iter()
        .filter(|m| m.score >= threshold)
        .map(|m| (m.entity_id, m.score))
        .collect()
}

/// The probe as it was: a full search, then the threshold.
fn before(store: &Store, name: &str, threshold: f64, top_k: usize) -> Result<ResolutionResult> {
    let index = LabelIndex::build(store)?;
    let embedding = store.embed_query(&build_resolution_text(name, &[]))?;
    let Some(frozen) = crate::moved_graphs::Frozen::of(store)? else {
        let scores = match embedding {
            Some(e) => {
                let found = store.vector_store().vector_search(&e, top_k * 3, None)?;
                Some(reaching(&found, threshold))
            }
            None => None,
        };
        return resolve_with_matches(
            store,
            &index,
            name,
            threshold,
            top_k,
            &[],
            scores.as_deref(),
        );
    };
    let mut candidates = Vec::new();
    if let Some(e) = embedding {
        let found = store
            .vector_store()
            .vector_search_where(&e, top_k * 3, None, &mut |id| {
                Ok(!frozen.holds_only(store, id, None)?)
            })?;
        candidates = embedding_candidates(store, &reaching(&found, threshold))?;
    }
    candidates.extend(index.candidates_where(name, threshold, |entry| {
        frozen.has_other_label(store, entry.entity_id, &entry.lower)
    })?);
    let candidates = selection::select(store, candidates, &[], top_k, selection::Ties::Iri)?;
    Ok(ResolutionResult {
        has_matches: !candidates.is_empty(),
        candidates,
        vector_scope: VectorScope::of(store),
    })
}

type Answer = (bool, Vec<(String, u64, String)>, VectorScope);

fn listed(candidates: &[EntityCandidate]) -> Vec<(String, u64, String)> {
    candidates
        .iter()
        .map(|c| (c.iri.clone(), c.score.to_bits(), c.matched_on.clone()))
        .collect()
}

fn answer(result: &ResolutionResult) -> Answer {
    (
        result.has_matches,
        listed(&result.candidates),
        result.vector_scope,
    )
}

#[test]
fn probes_answer_as_before() {
    let mut store = store(4000);
    // More than `top_k * 3` rows reach the threshold at every `top_k`.
    let harbor = vector(0, 0.0);
    let many = store.vector_search(&harbor, 5000, None).unwrap();
    assert!(reaching(&many, 0.92).len() > 3000);
    assert!(reaching(&many, 1.0).len() > 30, "exact ties");
    for moved in [false, true] {
        if moved {
            store.search_config_mut().moved_graphs = vec![MOVED.to_owned()].into();
        }
        for copy in [true, false] {
            store.search_config_mut().shared_vector_copy = copy;
            for threshold in [0.0, 0.85, 0.92, 1.0] {
                for top_k in [1, 10, 1000] {
                    for name in NAMES {
                        let old = before(&store, name, threshold, top_k).unwrap();
                        let new = resolve_probe(&store, name, &[], threshold, top_k).unwrap();
                        assert_eq!(
                            answer(&new),
                            answer(&old),
                            "{name} moved {moved} copy {copy} threshold {threshold} top_k {top_k}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn episodes_answer_as_before_with_exclusions() {
    let mut store = store(700);
    let texts: Vec<String> = NAMES.iter().map(|n| (*n).to_owned()).collect();
    let embeddings: Vec<Vec<f32>> = texts
        .iter()
        .map(|t| store.embed_query(t).unwrap().unwrap())
        .collect();
    let queries: Vec<&[f32]> = embeddings.iter().map(Vec::as_slice).collect();
    // Exclude some of the best matches, as a declared distinction does.
    let top = resolve_entity(&store, NAMES[0], &[], 0.85, 6).unwrap();
    let excluded: Vec<String> = top
        .candidates
        .iter()
        .step_by(2)
        .map(|c| c.iri.clone())
        .collect();
    let nodes: Vec<NodeQuery<'_>> = NAMES
        .iter()
        .map(|name| NodeQuery {
            name,
            iri: format!("urn:new:{name}"),
            properties: Vec::new(),
            declared_distinct: &excluded,
        })
        .collect();
    for copy in [true, false] {
        store.search_config_mut().shared_vector_copy = copy;
        for threshold in [0.0, 0.85, 0.92, 1.0] {
            for top_k in [1, 10, 1000] {
                let index = LabelIndex::build(&store).unwrap();
                let found = store
                    .vector_store()
                    .vector_search_batch(&queries, top_k * 3, None)
                    .unwrap();
                let mut old = Vec::new();
                for (name, found) in NAMES.iter().zip(&found) {
                    let scores = reaching(found, threshold);
                    let result = resolve_with_matches(
                        &store,
                        &index,
                        name,
                        threshold,
                        top_k,
                        &excluded,
                        Some(&scores),
                    )
                    .unwrap();
                    if result.has_matches {
                        assert!(!excluded.contains(&result.candidates[0].iri));
                        old.push(((*name).to_owned(), listed(&result.candidates)));
                    }
                }
                let new = resolve_nodes(&store, &nodes, threshold, top_k, false).unwrap();
                let hints: Vec<_> = new
                    .hints
                    .iter()
                    .map(|(name, c)| (name.clone(), listed(c)))
                    .collect();
                assert_eq!(
                    hints, old,
                    "copy {copy} threshold {threshold} top_k {top_k}"
                );
                assert_eq!(new.vector_scope, VectorScope::WholeStore);
            }
        }
    }
}

#[test]
fn an_empty_store_and_a_missing_provider_answer_as_before() {
    let mut empty = Store::open_in_memory().unwrap();
    empty.set_embedding_provider(Arc::new(Provider(DIMS)));
    let silent = without_provider(20);
    for store in [&empty, &silent] {
        for name in NAMES {
            let old = before(store, name, 0.85, 10).unwrap();
            let new = resolve_probe(store, name, &[], 0.85, 10).unwrap();
            assert_eq!(answer(&new), answer(&old));
        }
    }
    let named = resolve_probe(&silent, "Harbor", &[], 0.85, 10).unwrap();
    assert!(named.has_matches, "names still match without a provider");
}

#[test]
fn a_wrong_dimension_is_still_refused() {
    let mut store = store(20);
    store.set_embedding_provider(Arc::new(Provider(DIMS + 1)));
    for moved in [false, true] {
        if moved {
            store.search_config_mut().moved_graphs = vec![MOVED.to_owned()].into();
        }
        let old = before(&store, "Harbor", 1.0, 10).unwrap_err().to_string();
        assert!(old.contains("dimension mismatch"));
        let new = resolve_probe(&store, "Harbor", &[], 1.0, 10).unwrap_err();
        assert_eq!(new.to_string(), old);
        let batch = batch_vector_matches(&store, &["Harbor".to_owned()], 1.0, 10);
        assert_eq!(batch.unwrap_err().to_string(), old);
    }
}

#[test]
fn a_probe_without_a_match_reads_no_text_row() {
    use crate::vector::TEXT_ROWS;
    let mut store = store(200);
    for moved in [false, true] {
        if moved {
            store.search_config_mut().moved_graphs = vec![MOVED.to_owned()].into();
        }
        TEXT_ROWS.with(|c| c.set(0));
        let new = resolve_probe(&store, NAMES[2], &[], 0.92, 1000).unwrap();
        assert!(!new.has_matches);
        batch_vector_matches(&store, &[NAMES[2].to_owned()], 0.92, 1000).unwrap();
        assert_eq!(TEXT_ROWS.with(std::cell::Cell::get), 0);
        let old = before(&store, NAMES[2], 0.92, 1000).unwrap();
        assert_eq!(answer(&new), answer(&old));
        assert!(TEXT_ROWS.with(std::cell::Cell::get) > 100, "as it was");
    }
}
