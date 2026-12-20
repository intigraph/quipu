//! Post-state SHACL cost of GitHub deliveries that name one hot repository.
//!
//! The repository carries `HOT_PROVENANCE` outgoing `prov:wasGeneratedBy`
//! facts (one per delivery) and `HOT_INCOMING` incoming `inGitHubRepository`
//! edges, as in production. With `EPISODE_SHAPES_DIR` set, every `.ttl` there
//! is loaded under its own name, like a deployment's stored shape sets
//! (rewrite them to the fixture namespace first). Each batch size runs under
//! the global plan's focus context, the full context an unbounded global plan
//! loads (before), and per-focus context (after), reporting the context
//! entries and post-state SHACL time per episode.
use super::github_scaling_tests::{GRAPH, NS, batched_episode, fixture, phase_values};
use crate::Value;
use crate::store::shacl_focus_context::{FocusMode, with_focus_mode};
use std::time::Instant;

fn env(name: &str, default: usize) -> usize {
    std::env::var(name).map_or(default, |s| s.parse().unwrap())
}

fn hot_repository(store: &mut crate::Store, provenance: usize, incoming: usize) {
    let graph = store.lookup(GRAPH).unwrap().unwrap();
    let repo = store
        .lookup(&format!("{NS}github.R_repo"))
        .unwrap()
        .unwrap();
    let generated = store
        .intern("http://www.w3.org/ns/prov#wasGeneratedBy")
        .unwrap();
    let in_repo = store.intern(&format!("{NS}inGitHubRepository")).unwrap();
    let tx = store.latest_tx_id().unwrap();
    store.conn.execute_batch("BEGIN").unwrap();
    let mut insert = store
        .conn
        .prepare("INSERT INTO facts(e,a,v,g,tx,valid_from,op) VALUES(?1,?2,?3,?4,?5,?6,1)")
        .unwrap();
    for i in 0..provenance.max(incoming) {
        if i < provenance {
            let episode = store.intern(&format!("{NS}episode-{i}")).unwrap();
            insert
                .execute(rusqlite::params![
                    repo,
                    generated,
                    Value::Ref(episode).to_bytes(),
                    graph,
                    tx,
                    "2026-12-01T00:00:00Z"
                ])
                .unwrap();
        }
        if i < incoming {
            let member = store.intern(&format!("{NS}member-{i}")).unwrap();
            insert
                .execute(rusqlite::params![
                    member,
                    in_repo,
                    Value::Ref(repo).to_bytes(),
                    graph,
                    tx,
                    "2026-12-01T00:00:00Z"
                ])
                .unwrap();
        }
    }
    drop(insert);
    store.conn.execute_batch("COMMIT").unwrap();
}

fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}

#[test]
fn github_episode_batches_agree_with_full_focus_context() {
    fn outcome(result: crate::Result<serde_json::Value>) -> (bool, Vec<String>) {
        match result {
            Ok(_) => (true, Vec::new()),
            Err(crate::Error::ValidationFailed { mut messages, .. }) => {
                messages.sort();
                (false, messages)
            }
            Err(error) => panic!("unexpected episode error: {error}"),
        }
    }

    let (_narrow_dir, mut narrow) = fixture(1_000);
    let (_full_dir, mut full) = fixture(1_000);
    hot_repository(&mut narrow, 2_000, 2_000);
    hot_repository(&mut full, 2_000, 2_000);
    let mut offset = 2_000_000;
    let mut refusals = 0;
    for batch in [1, 2, 5, 10] {
        for invalid in [false, true] {
            let mut payload = batched_episode(offset, batch);
            if invalid {
                // Corrupt the last delivery so every batch exercises refusal.
                payload["nodes"][(batch - 1) * 2]["properties"]["githubRunAttempt"] =
                    serde_json::json!(0);
            }
            let expected = outcome(with_focus_mode(FocusMode::Full, || {
                crate::tool_episode(&mut full, &payload)
            }));
            let actual = outcome(crate::tool_episode(&mut narrow, &payload));
            assert_eq!(actual, expected, "batch={batch}, invalid={invalid}");
            assert_eq!(actual.0, !invalid, "corpus must exercise both verdicts");
            refusals += usize::from(!actual.0);
            offset += batch;
        }
    }
    assert_eq!(refusals, 4);
}

#[test]
#[ignore = "explicit hot-repository SHACL benchmark"]
fn github_hot_repository_shacl_bench() {
    let provenance = env("HOT_PROVENANCE", 100_000);
    let incoming = env("HOT_INCOMING", 175_000);
    let samples = env("EPISODE_SCALE_SAMPLES", 5);
    let (_dir, mut store) = fixture(1_000);
    hot_repository(&mut store, provenance, incoming);
    if let Ok(dir) = std::env::var("EPISODE_SHAPES_DIR") {
        let mut files: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "ttl"))
            .collect();
        files.sort();
        assert!(
            !files.is_empty(),
            "shape directory must contain Turtle sets"
        );
        let count = files.len();
        for path in files {
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            let ttl = std::fs::read_to_string(&path).unwrap();
            store
                .load_shapes(&name, &ttl, "2026-12-01T00:00:00Z")
                .unwrap_or_else(|error| panic!("cannot load benchmark shape set {name}: {error}"));
        }
        println!("hot_repo_shapes loaded={count}");
    }
    let shapes = store.get_combined_shapes().unwrap().unwrap_or_default();
    let reject = crate::shacl::split_shapes_by_policy(&shapes).reject;
    let plan = crate::shacl::Validator::from_turtle(&reject)
        .unwrap()
        .cardinality_plan()
        .unwrap();
    println!(
        "hot_repo_plan global_bounded={} per_focus_bounded={} shared_bounded={} incoming={:?}",
        plan.subject_context_bounded,
        plan.focus_reach.bounded,
        plan.focus_reach.shared.bounded,
        plan.incoming_predicates
    );
    let mut offset = 2_000_000;
    let client = "hot-repo-bench";
    let shacl_phase = crate::episode_profile::Phase::ShaclValidation as usize;
    for batch in [1, 2, 5, 10] {
        // The global plan's sh:node reuse check depends on shape visit order,
        // so one compilation narrows and another loads every focus in full.
        // Unbounded, it loads exactly what `Full` loads: report both.
        for (label, mode) in [
            ("before-global-as-compiled", FocusMode::Global),
            ("before-global-unbounded", FocusMode::Full),
            ("after-per-focus", FocusMode::PerFocus),
        ] {
            let (mut facts, mut shacl, mut wall) = (Vec::new(), Vec::new(), Vec::new());
            let mut phase_seconds = Vec::new();
            let mut refused = 0;
            let mut first_error = None;
            for n in 0..=samples {
                let payload = batched_episode(offset + n * batch, batch);
                store.take_poststate_profile();
                let before = phase_values(client, "sum")[shacl_phase];
                let started = Instant::now();
                let result = with_focus_mode(mode, || {
                    let prepared = crate::tool_episode_prepare(&store, &payload)?;
                    crate::episode_profile::observe_episode(client, || {
                        let _writer = crate::episode_profile::writer_window();
                        match prepared {
                            Some(prepared) => crate::tool_episode_commit(&mut store, prepared),
                            None => crate::tool_episode(&mut store, &payload),
                        }
                    })
                });
                let elapsed = started.elapsed().as_secs_f64();
                let profile = store.take_poststate_profile();
                if let Err(error) = &result {
                    refused += 1;
                    first_error.get_or_insert_with(|| error.to_string());
                }
                if n == 0 {
                    continue; // cold
                }
                facts.push(profile.check_facts as f64);
                let seconds = phase_values(client, "sum")[shacl_phase] - before;
                assert!(seconds > 0., "SHACL phase observation must be active");
                phase_seconds.push(seconds);
                shacl.push(
                    (profile.load + profile.split + profile.plan + profile.check).as_secs_f64(),
                );
                wall.push(elapsed);
            }
            offset += (samples + 1) * batch;
            println!(
                "hot_repo batch={batch} mode={label} median_context_facts={} median_shacl_s={:.4} \
                 median_shacl_phase_s={:.4} median_episode_s={:.4} refused={refused}/{}",
                median(facts),
                median(shacl),
                median(phase_seconds),
                median(wall),
                samples + 1
            );
            if let Some(error) = first_error {
                println!(
                    "hot_repo batch={batch} mode={label} first_error={}",
                    error.chars().take(300).collect::<String>()
                );
            }
        }
    }
}

/// Orthogonal queries and history exercise the scan without suggesting
/// unrelated entities as matches.
struct ProbeEmbedder;

impl crate::EmbeddingProvider for ProbeEmbedder {
    fn dimension(&self) -> usize {
        384
    }
    fn embed_text(&self, _: &str) -> crate::Result<Vec<f32>> {
        let mut vector = vec![0.; self.dimension()];
        vector[0] = 1.;
        Ok(vector)
    }
}

fn seed_history(store: &crate::Store, extra: usize, members: usize) {
    let label = store
        .intern("http://www.w3.org/2000/01/rdf-schema#label")
        .unwrap();
    let membership = store.intern(&format!("{NS}inGitHubRepository")).unwrap();
    let tx = store.latest_tx_id().unwrap();
    let mut vector = vec![0.; 384];
    vector[1] = 1.;
    let bytes = crate::vector::f32_slice_to_bytes(&vector);
    store.conn.execute_batch("BEGIN").unwrap();
    let mut fact = store.conn.prepare(
        "INSERT INTO facts(e,a,v,g,tx,valid_from,op) VALUES(?1,?2,?3,?4,?5,'2026-12-01T00:00:00Z',1)"
    ).unwrap();
    let mut embedding = store.conn.prepare(
        "INSERT INTO vectors(entity_id,text,embedding,valid_from) VALUES(?1,?2,?3,'2026-12-01')"
    ).unwrap();
    for i in 0..=extra {
        let (graph, repo) = if i == 0 {
            (
                store.lookup(GRAPH).unwrap().unwrap(),
                store
                    .lookup(&format!("{NS}github.R_repo"))
                    .unwrap()
                    .unwrap(),
            )
        } else {
            let graph = store.intern(&format!("{GRAPH}/{i}")).unwrap();
            let repo = store.intern(&format!("{NS}github.R_other_{i}")).unwrap();
            fact.execute(rusqlite::params![
                repo,
                label,
                Value::Str(format!("other/project-{i}")).to_bytes(),
                graph,
                tx
            ])
            .unwrap();
            (graph, repo)
        };
        for j in 0..members {
            let name = format!("history-{i}-{j}");
            let id = store.intern(&format!("{NS}{name}")).unwrap();
            for (a, v) in [
                (label, Value::Str(name.clone())),
                (membership, Value::Ref(repo)),
            ] {
                fact.execute(rusqlite::params![id, a, v.to_bytes(), graph, tx])
                    .unwrap();
            }
            embedding
                .execute(rusqlite::params![id, name, bytes])
                .unwrap();
        }
    }
    store.conn.execute_batch("COMMIT").unwrap();
}

type Triples = Vec<(String, String, String)>;

fn target_facts(store: &crate::Store) -> Triples {
    let graph = store.lookup(GRAPH).unwrap().unwrap();
    let mut triples = Vec::new();
    for fact in store.current_facts_in_graph(graph).unwrap() {
        let attr = store.resolve(fact.attribute).unwrap();
        let value = match fact.value {
            Value::Ref(id) => format!("<{}>", store.resolve(id).unwrap()),
            _ if attr == "http://www.w3.org/ns/prov#generatedAtTime" => "<clock>".into(),
            literal => format!("{literal:?}"),
        };
        triples.push((store.resolve(fact.entity).unwrap(), attr, value));
    }
    triples.sort();
    triples
}

fn layout_sample(
    extra: usize,
    members: usize,
    known: bool,
    invalid: bool,
    sample: usize,
) -> (serde_json::Value, Triples) {
    use crate::episode_profile::{Phase, Request, preparing, writer_window};
    let (_dir, mut store) = fixture(0);
    hot_repository(&mut store, members, members);
    let mut payload = batched_episode(2_000_000, 1);
    if known {
        let mut prior = payload.clone();
        prior["name"] = serde_json::json!("prior");
        crate::tool_episode(&mut store, &prior).unwrap();
    }
    if invalid {
        payload["nodes"][0]["properties"]["githubRunAttempt"] = serde_json::json!(0);
    }
    seed_history(&store, extra, members);
    store.set_embedding_provider(std::sync::Arc::new(ProbeEmbedder));
    let config = store.resolution_config_mut();
    config.enabled = true;
    config.strict_mode = false;
    config.cache_labels = false;
    let initial = target_facts(&store);
    let count = |sql| {
        store
            .conn
            .query_row(sql, [], |row| row.get::<_, i64>(0))
            .unwrap()
    };
    let facts = count("SELECT count(*) FROM facts WHERE op=1 AND valid_to IS NULL");
    let labels = count(
        "SELECT count(*) FROM facts WHERE op=1 AND valid_to IS NULL AND a=(SELECT id FROM terms WHERE iri='http://www.w3.org/2000/01/rdf-schema#label')",
    );
    let vectors = count("SELECT count(*) FROM vectors");
    assert_eq!(vectors, i64::try_from((extra + 1) * members).unwrap());
    let client = "github-layout";
    let before_count = phase_values(client, "count");
    let before = phase_values(client, "sum");
    store.take_poststate_profile();
    let start = Instant::now();
    let request = Request::new(start);
    request.enter(Phase::ReaderPreparation);
    let prepared = preparing(Some(request.clone()), || {
        crate::tool_episode_prepare(&store, &payload)
    })
    .unwrap()
    .expect("two-phase resolution");
    let (result, held) = request.writer(|| {
        let _window = writer_window();
        let acquired = Instant::now();
        let result = crate::tool_episode_commit(&mut store, prepared);
        (result, acquired.elapsed().as_secs_f64())
    });
    let wall = request
        .finish(crate::metrics::metrics(), client, start)
        .as_secs_f64();
    let profile = store.take_poststate_profile();
    let post = (profile.load + profile.split + profile.plan + profile.check).as_secs_f64();
    let after = phase_values(client, "sum");
    let after_count = phase_values(client, "count");
    let phase = |p: Phase| {
        assert_eq!(
            after_count[p as usize] - before_count[p as usize],
            1.,
            "missing or concurrent {p:?}"
        );
        let seconds = after[p as usize] - before[p as usize];
        if known && matches!(p, Phase::ReaderLabelIndex | Phase::ReaderVectorMatch) {
            assert_eq!(seconds, 0.);
        } else {
            assert!(seconds > 0., "missing {p:?}");
        }
        seconds
    };
    let matching = phase(Phase::ReaderMatching);
    let index = phase(Phase::ReaderLabelIndex);
    let vector = phase(Phase::ReaderVectorMatch);
    let revalidate = phase(Phase::Resolution);
    let reader = phase(Phase::ReaderShacl);
    let check = phase(Phase::ShaclPreparationCheck);
    let shacl = phase(Phase::ShaclValidation);
    assert!(wall >= held && held > 0.);
    let final_state = target_facts(&store);
    let verdict =
        match result {
            Ok(mut value) => {
                assert!(!invalid);
                assert_eq!(value["outcome"], "created");
                assert_eq!(value["episode"], payload["name"]);
                assert!(profile.runs > 0 && post > 0. && profile.check_facts > 0);
                for node in payload["nodes"].as_array().unwrap() {
                    let iri = format!("{NS}{}", node["name"].as_str().unwrap());
                    assert!(final_state.iter().any(|(s, _, _)| s == &iri));
                    if known {
                        assert!(value["resolution_hints"].as_array().unwrap().iter().any(
                            |hint| hint["node"] == node["name"]
                                && hint["candidates"][0]["iri"] == iri
                                && hint["candidates"][0]["matched_on"] == "exact_iri"
                        ));
                    }
                }
                value.as_object_mut().unwrap().remove("tx_id");
                value
            }
            Err(crate::Error::ValidationFailed { mut messages, .. }) => {
                assert!(invalid && !messages.is_empty());
                assert_eq!(initial, final_state);
                messages.sort();
                serde_json::json!(messages)
            }
            Err(error) => panic!("{error}"),
        };
    let rss = std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| {
            status.lines().find_map(|line| {
                line.strip_prefix("VmHWM:")
                    .map(str::trim)
                    .map(str::to_owned)
            })
        });
    println!(
        "layout sample={sample} extra={extra} members={members} known={known} invalid={invalid} target={} facts={facts} labels={labels} vectors={vectors} matching={matching:.9} index={index:.9} vector={vector:.9} revalidate={revalidate:.9} reader_shacl={reader:.9} check={check:.9} post={post:.9} writer_shacl={shacl:.9} hold={held:.9} wall={wall:.9} process_peak={rss:?}",
        initial.len()
    );
    (verdict, final_state)
}

#[test]
#[ignore = "explicit paired repository layout benchmark"]
fn github_repository_layout_bench() {
    let members = env("LAYOUT_MEMBERS", 32);
    let extra = env("LAYOUT_EXTRA", 2);
    let samples = env("EPISODE_SCALE_SAMPLES", 1);
    assert!((1..=20).contains(&extra) && (1..=100).contains(&samples));
    assert!((1..=100_000 / (extra + 1)).contains(&members));
    for sample in 0..samples {
        for known in [false, true] {
            for invalid in [false, true] {
                let order = if sample % 2 == 0 {
                    [0, extra]
                } else {
                    [extra, 0]
                };
                let [a, b] = order.map(|n| layout_sample(n, members, known, invalid, sample));
                assert_eq!(a, b, "sample={sample} known={known} invalid={invalid}");
            }
        }
    }
}
