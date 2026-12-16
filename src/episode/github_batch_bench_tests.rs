//! Batch-size benchmark for GitHub delivery episodes with SHACL and deferred
//! automatic embedding enabled. Each episode carries `batch` deliveries; the
//! probe reports per-phase writer seconds at batch sizes 1, 2, 5 and 10.
use super::github_scaling_tests::{GRAPH, NS, batched_episode, fixture, phase_values};
use crate::embedding::EmbeddingProvider;
use serde_json::json;
use std::{
    cell::RefCell,
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

thread_local! {
    static SQL: RefCell<HashMap<String, (u32, Duration)>> = RefCell::new(HashMap::new());
}

fn sql_profile(sql: &str, elapsed: Duration) {
    SQL.with(|s| {
        let mut s = s.borrow_mut();
        let slot = s.entry(sql.chars().take(160).collect()).or_default();
        slot.0 += 1;
        slot.1 += elapsed;
    });
}

fn print_sql(batch: usize) {
    let mut rows: Vec<_> = SQL.with(|s| s.take().into_iter().collect());
    rows.sort_by_key(|(_, (_, d))| std::cmp::Reverse(*d));
    for (sql, (n, d)) in rows.into_iter().take(12) {
        println!(
            "github_batch_sql batch={batch} calls={n} ms={:.2} sql={sql}",
            d.as_secs_f64() * 1e3
        );
    }
}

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

pub(super) struct BatchCost {
    pub(super) total: f64,
    pub(super) writer: f64,
    reader: f64,
    pub(super) phases: Vec<f64>,
    pub(super) poststate: [f64; 4],
}

/// Commit `samples` warm episodes of `batch` deliveries each and return the
/// median writer cost per episode, with per-phase medians.
pub(super) fn measure(
    store: &mut crate::Store,
    batch: usize,
    samples: usize,
    offset: usize,
    client: &str,
    make_payload: fn(usize, usize) -> serde_json::Value,
) -> BatchCost {
    let mut totals = Vec::new();
    let mut readers = Vec::new();
    let mut writers = Vec::new();
    let mut poststate: [Vec<f64>; 4] = std::array::from_fn(|_| Vec::new());
    let mut phases: Vec<Vec<f64>> = vec![Vec::new(); crate::episode_profile::Phase::ALL.len()];
    for n in 0..=samples {
        let payload = make_payload(offset + n * batch, batch);
        store.take_poststate_profile();
        let before = phase_values(client, "sum");
        let started = Instant::now();
        let prepared = crate::tool_episode_prepare(store, &payload)
            .unwrap()
            .unwrap();
        let writer = Instant::now();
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
        let held = writer.elapsed().as_secs_f64();
        let total = started.elapsed().as_secs_f64();
        assert_eq!(result.unwrap()["outcome"], "created");
        let profile = store.take_poststate_profile();
        if n == 0 {
            continue; // cold
        }
        for (slot, duration) in
            poststate
                .iter_mut()
                .zip([profile.load, profile.split, profile.plan, profile.check])
        {
            slot.push(duration.as_secs_f64());
        }
        totals.push(total);
        readers.push(total - held);
        writers.push(held);
        for ((slot, after), before) in phases
            .iter_mut()
            .zip(phase_values(client, "sum"))
            .zip(before)
        {
            slot.push(after - before);
        }
    }
    BatchCost {
        total: median(totals),
        writer: median(writers),
        reader: median(readers),
        phases: phases.into_iter().map(median).collect(),
        poststate: poststate.map(median),
    }
}

fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}

pub(super) fn embedding_store(size: usize) -> (tempfile::TempDir, crate::Store) {
    let (dir, mut store) = fixture(size);
    configure(&mut store);
    (dir, store)
}

fn configure(store: &mut crate::Store) {
    store.set_base_ns(NS);
    store.shacl_config_mut().validate_on_write = true;
    store.resolution_config_mut().enabled = true;
    store.resolution_config_mut().strict_mode = false;
    store.resolution_config_mut().cache_labels = true;
    store.prepare_resolution_index().unwrap();
    store.set_embedding_provider(Arc::new(LengthEmbedder));
    store.embedding_config_mut().auto_embed = true;
    store.set_defer_auto_embed(true);
}

/// Activate and fully backfill the keyword index, like a server whose search
/// configuration enables it (the default for a fresh store).
pub(super) fn keyword_index(store: &mut crate::Store) {
    store.search_config_mut().keyword = true;
    store.initialize_lexical_index().unwrap();
    while !store.backfill_lexical_batch(10_000).unwrap().complete {}
}

/// A shape set of `count` node shapes for classes no GitHub delivery uses,
/// approximating a deployment whose stored shapes cover many other domains.
pub(super) fn unrelated_shapes(count: usize) -> String {
    let mut ttl = String::from(
        "@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
         @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\n\
         @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
         @prefix o: <https://other.example/ontology/> .\n\n",
    );
    for i in 0..count {
        ttl.push_str(&format!(
            "o:Shape{i} a sh:NodeShape ;\n  sh:targetClass o:Class{i} ;\n\
             \x20 sh:property [ sh:path rdfs:label ; sh:minCount 1 ; sh:datatype xsd:string ] ;\n\
             \x20 sh:property [ sh:path o:status{i} ; sh:maxCount 1 ; sh:in (\"open\" \"closed\") ] ;\n\
             \x20 sh:property [ sh:path o:owner{i} ; sh:class o:Class{} ] .\n\n",
            (i + 1) % count.max(1)
        ));
    }
    ttl
}

#[test]
#[ignore = "explicit batch-size delivery benchmark"]
#[allow(deprecated)]
fn github_batch_size_bench() {
    let size = std::env::var("EPISODE_SCALE_SIZE").map_or(300_000, |s| s.parse().unwrap());
    let samples: usize = std::env::var("EPISODE_SCALE_SAMPLES").map_or(10, |s| s.parse().unwrap());
    let extra: usize = std::env::var("EPISODE_EXTRA_SHAPES").map_or(0, |s| s.parse().unwrap());
    let (_dir, mut store) = embedding_store(size);
    if extra > 0 {
        store
            .load_shapes("other", &unrelated_shapes(extra), "2026-12-01T00:00:00Z")
            .unwrap();
    }
    if std::env::var("EPISODE_VECTOR_CORPUS").is_ok_and(|v| v == "1") {
        // One current vector per historical entity, like a deployment that
        // has embedded its corpus.
        store
            .conn
            .execute_batch(
                "INSERT INTO vectors(entity_id,text,embedding,valid_from) \
             SELECT id, 'history text ' || id, zeroblob(32), '2026-11-01T00:00:00Z' FROM terms \
             WHERE id NOT IN (SELECT entity_id FROM vectors)",
            )
            .unwrap();
    }
    if std::env::var("EPISODE_KEYWORD").is_ok_and(|v| v == "1") {
        keyword_index(&mut store);
    }
    if std::env::var("EPISODE_SUBSTRING").is_ok_and(|v| v == "1") {
        while !store.backfill_substring_batch(10_000).unwrap().complete {}
    }
    if std::env::var("EPISODE_LEXICAL").is_ok_and(|v| v == "1") {
        // Activate the keyword index, entity documents included, as a
        // deployment that ran the explicit lexical backfill has.
        while !store.backfill_lexical_batch(10_000).unwrap().complete {}
    }
    if std::env::var("EPISODE_ANALYZE").is_ok_and(|v| v == "1") {
        store.conn.execute_batch("ANALYZE").unwrap();
    }
    if let Ok(directory) = std::env::var("EPISODE_SHAPES_DIR") {
        let mut paths: Vec<_> = std::fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "ttl"))
            .collect();
        paths.sort();
        assert!(!paths.is_empty(), "the shape-set directory is empty");
        for path in paths {
            let name = path.file_stem().unwrap().to_string_lossy();
            store
                .load_shapes(
                    &name,
                    &std::fs::read_to_string(&path).unwrap(),
                    "2026-12-02T00:00:00Z",
                )
                .unwrap_or_else(|error| panic!("shape set {}: {error}", path.display()));
        }
        println!(
            "github_batch_shapes count={} bytes={}",
            store.list_shapes().unwrap().len(),
            store.get_combined_shapes().unwrap().unwrap().len()
        );
    }
    let mut offset = 1_000_000;
    for batch in [1, 2, 5, 10] {
        let client = format!("github-batch-{batch}");
        let profile = std::env::var("EPISODE_SQL_PROFILE").is_ok_and(|v| v == "1");
        if profile {
            store.conn.profile(Some(sql_profile));
        }
        let cost = measure(&mut store, batch, samples, offset, &client, batched_episode);
        if profile {
            store.conn.profile(None);
            print_sql(batch);
        }
        offset += (samples + 1) * batch;
        println!(
            "github_batch_size batch={batch} median_total_s={:.6} median_writer_s={:.6}",
            cost.total, cost.writer
        );
        for (phase, seconds) in ["load", "split", "plan", "check"]
            .into_iter()
            .zip(cost.poststate)
        {
            println!("github_batch_poststate batch={batch} phase={phase} seconds={seconds:.6}");
        }
        for (phase, seconds) in crate::episode_profile::Phase::ALL.iter().zip(&cost.phases) {
            if *seconds > 0.0005 {
                println!(
                    "github_batch_size_phase batch={batch} phase={} seconds={seconds:.6}",
                    phase.name()
                );
            }
        }
    }
    let graph = store.lookup(GRAPH).unwrap().unwrap();
    let repo = store
        .lookup(&format!("{NS}github.R_repo"))
        .unwrap()
        .unwrap();
    assert!(store.entity_in_graph(repo, graph).unwrap());
    // Outside every timed sample, prove that the loaded GitHub guards still
    // apply. A successfully loaded but mismatched namespace is insufficient.
    let mut invalid = batched_episode(offset, 1);
    invalid["nodes"][0]["properties"]
        .as_object_mut()
        .unwrap()
        .remove("githubActivityKey");
    let error = crate::tool_episode(&mut store, &invalid).unwrap_err();
    assert!(
        matches!(error, crate::Error::ValidationFailed { violations, .. } if violations > 0),
        "expected a SHACL refusal, got {error}"
    );
    println!("github_batch_shape_guard missing_activity_key=rejected");
}

/// Durable SQLite commits made by one episode commit plus its deferred
/// embedding application.
fn commits_for(store: &mut crate::Store, first: usize, batch: usize) -> (usize, usize) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let count = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&count);
    let payload = batched_episode(first, batch);
    let prepared = crate::tool_episode_prepare(store, &payload)
        .unwrap()
        .unwrap();
    store
        .conn
        .commit_hook(Some(move || {
            seen.fetch_add(1, Ordering::Relaxed);
            false
        }))
        .unwrap();
    let result = crate::tool_episode_commit(store, prepared).unwrap();
    let episode = count.swap(0, Ordering::Relaxed);
    let work = store.take_deferred_embed().unwrap();
    let vectors: Vec<_> = work
        .texts()
        .into_iter()
        .map(|text| LengthEmbedder.embed_text(text).unwrap())
        .collect();
    assert_eq!(
        store.apply_deferred_embed(&work, &vectors).unwrap(),
        vectors.len()
    );
    store.conn.commit_hook(None::<fn() -> bool>).unwrap();
    assert_eq!(result["outcome"], "created");
    (episode, count.load(Ordering::Relaxed))
}

#[test]
fn github_episode_commits_do_not_grow_with_new_terms() {
    let (_dir, mut store) = embedding_store(400);
    // Warm: the first delivery interns shared predicates and the graph.
    commits_for(&mut store, 0, 1);
    let (single, single_apply) = commits_for(&mut store, 10, 1);
    let (batch, batch_apply) = commits_for(&mut store, 100, 10);
    // Each new activity, run and episode IRI was its own WAL commit, as was
    // each retired vector; the deferred vectors were two commits per entity.
    assert_eq!(
        single, batch,
        "episode commits grew with the batch: {single} vs {batch}"
    );
    assert!(single <= 4, "single delivery made {single} commits");
    assert_eq!((single_apply, batch_apply), (1, 1));
    let graph = store.lookup(GRAPH).unwrap().unwrap();
    let run = store
        .lookup(&format!("{NS}github.WFR_109"))
        .unwrap()
        .unwrap();
    assert!(store.entity_in_graph(run, graph).unwrap());
    assert!(!store.entity_in_graph(run, 0).unwrap());
    let vectors: i64 = store
        .conn
        .query_row(
            "SELECT count(*) FROM vectors WHERE entity_id=?1 AND valid_to IS NULL",
            [run],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(vectors, 1);
}

#[test]
fn github_keyword_refresh_commits_do_not_grow_with_touched_entities() {
    let (_dir, mut store) = embedding_store(400);
    while !store.backfill_lexical_batch(10_000).unwrap().complete {}
    commits_for(&mut store, 0, 1);
    let (single, _) = commits_for(&mut store, 10, 1);
    let (batch, _) = commits_for(&mut store, 100, 10);
    // Each touched entity's keyword document was refreshed in its own
    // autocommit savepoint: one WAL commit per node after the fact commit.
    assert_eq!(
        single, batch,
        "keyword refresh commits grew with the batch: {single} vs {batch}"
    );
    assert!(single <= 5, "single delivery made {single} commits");
    let run = store
        .lookup(&format!("{NS}github.WFR_109"))
        .unwrap()
        .unwrap();
    let hits = store
        .keyword_search_hits_in_graphs(
            "WFR_109",
            5,
            None,
            None,
            &[store.lookup(GRAPH).unwrap().unwrap()],
        )
        .unwrap();
    assert!(
        hits.iter().any(|h| h.matched.entity_id == run),
        "{}",
        hits.len()
    );
}

#[test]
fn github_episode_refusal_rolls_back_new_terms() {
    let (_dir, mut store) = embedding_store(200);
    let mut invalid = batched_episode(500, 2);
    invalid["nodes"][2]["properties"]["githubStatus"] = json!("invalid");
    assert!(crate::tool_episode(&mut store, &invalid).is_err());
    assert!(store.conn.is_autocommit());
    for name in ["github.WFR_500", "github.WFR_501"] {
        assert!(store.lookup(&format!("{NS}{name}")).unwrap().is_none());
    }
    let valid = batched_episode(500, 2);
    assert_eq!(
        crate::tool_episode(&mut store, &valid).unwrap()["outcome"],
        "created"
    );
    assert!(
        store
            .lookup(&format!("{NS}github.WFR_501"))
            .unwrap()
            .is_some()
    );
}

/// Restore identical history for each batch. Run on both revisions with the
/// same inputs. No external model or network access is needed.
#[test]
#[ignore = "disk-backed GitHub repository replay"]
fn github_repository_restore_bench() {
    use super::github_embedding_text_bench_tests::{delivery, repeat_repository_claims};
    let count = |name, default| std::env::var(name).map_or(default, |s| s.parse().unwrap());
    let samples = count("EPISODE_SCALE_SAMPLES", 7);
    assert!(samples > 0);
    let (dir, mut seed) = fixture(count("EPISODE_SCALE_SIZE", 30_000));
    let extra = count("EPISODE_EXTRA_SHAPES", 1500);
    if extra > 0 {
        seed.load_shapes("other", &unrelated_shapes(extra), "2026-12-02T00:00:00Z")
            .unwrap();
    }
    repeat_repository_claims(&seed, count("EPISODE_REPO_CLAIMS", 100_000));
    let image = dir.path().join("image.db");
    seed.conn
        .execute("VACUUM INTO ?1", [image.to_str().unwrap()])
        .unwrap();
    drop(seed);
    let mut single = 0.;
    for batch in [1, 2, 5, 10] {
        let path = dir.path().join(format!("batch-{batch}.db"));
        std::fs::copy(&image, &path).unwrap();
        let mut store = crate::Store::open(path.to_str().unwrap()).unwrap();
        configure(&mut store);
        let cost = measure(
            &mut store,
            batch,
            samples,
            1_000_000,
            &format!("github-restore-{batch}"),
            delivery,
        );
        if batch == 1 {
            single = cost.total;
        }
        println!(
            "restore batch={batch} total={:.6} reader={:.6} writer={:.6} ratio={:.3}",
            cost.total,
            cost.reader,
            cost.writer,
            cost.total / single
        );
        for (phase, seconds) in crate::episode_profile::Phase::ALL.iter().zip(cost.phases) {
            if seconds > 0. {
                println!("restore_phase batch={batch} {}={seconds:.6}", phase.name());
            }
        }
    }
}
