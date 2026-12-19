//! Offline control for deliveries that reference an already-asserted repository.
use crate::{Store, Value};
use serde_json::json;
use std::{
    cell::RefCell,
    time::{Duration, Instant},
};

pub(super) const NS: &str = "https://example.org/";
pub(super) const GRAPH: &str = "https://example.org/operational/github";
const TS: &str = "2026-12-01T00:00:00Z";
const SHAPES: &str = include_str!("github_shapes_test.ttl");

#[path = "github_reader_profile_tests.rs"]
mod reader_profile;

thread_local! {
    static SQL: RefCell<Vec<(String, Duration)>> = const { RefCell::new(Vec::new()) };
}
fn sql_profile(sql: &str, elapsed: Duration) {
    if elapsed >= Duration::from_millis(5) {
        SQL.with(|s| s.borrow_mut().push((sql.to_owned(), elapsed)));
    }
}

pub(super) fn episode(n: usize) -> serde_json::Value {
    let key = format!("{}{}", delivery_key(n), delivery_key(n + 1));
    let activity = format!("github.activity.{}", delivery_key(n));
    let run = format!("github.WFR_{n}");
    // Repository metadata is gated by the producer's prior successful digest.
    json!({"name":format!("github:{n:032x}"), "graph":GRAPH, "group_id":"github",
      "episode_body":"GitHub workflow_run.completed in example/project",
      "source":"github:workflow_run.completed", "nodes":[
        {"name":activity, "type":"GitHubActivity", "description":format!("workflow_run.completed on example/project workflow_run WFR_{n}"),
         "properties":{"sourceKind":"observed", "githubEventKind":"workflow_run.completed",
         "githubActivityKey":key, "occurredAt":TS, "githubStatus":"completed",
         "githubConclusion":"success", "githubRunAttempt":1, "commitSha":"a".repeat(40)}},
        {"name":run, "type":"GitHubWorkflowRun", "description":format!("example/project workflow_run WFR_{n}"),
         "properties":{"githubNodeId":format!("WFR_{n}"), "githubName":"CI", "commitSha":"a".repeat(40)}}],
      "edges":[{"source":activity,"target":run,"relation":"aboutGitHubEntity"},
        {"source":activity,"target":"github.R_repo","relation":"inGitHubRepository"},
        {"source":run,"target":"github.R_repo","relation":"inGitHubRepository"}]})
}

fn delivery_key(n: usize) -> String {
    fn mix(mut v: u64) -> u64 {
        v = (v ^ (v >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        v = (v ^ (v >> 27)).wrapping_mul(0x94d049bb133111eb);
        v ^ (v >> 31)
    }
    format!(
        "{:016x}{:016x}",
        mix(n as u64),
        mix((n as u64).wrapping_add(0x9e3779b97f4a7c15))
    )
}

/// One episode carrying `batch` consecutive deliveries, as a batching
/// producer submits them: every delivery keeps its own activity and run.
pub(super) fn batched_episode(first: usize, batch: usize) -> serde_json::Value {
    let mut payload = episode(first);
    payload["name"] = json!(format!("github-batch:{first:032x}:{batch}"));
    for n in first + 1..first + batch {
        let more = episode(n);
        for key in ["nodes", "edges"] {
            let extra = more[key].as_array().unwrap().clone();
            payload[key].as_array_mut().unwrap().extend(extra);
        }
    }
    payload
}

pub(super) fn reused_subject_episode(n: usize) -> serde_json::Value {
    let mut payload = episode(n);
    payload["nodes"][1]["name"] = json!("github.WFR_shared");
    payload["nodes"][1]["properties"]["githubNodeId"] = json!("WFR_shared");
    payload["edges"][0]["target"] = json!("github.WFR_shared");
    payload["edges"][2]["source"] = json!("github.WFR_shared");
    payload
}

pub(super) fn phase_values(client: &str, suffix: &str) -> Vec<f64> {
    let rendered = crate::metrics::metrics().render(0, 0, 0, None);
    crate::episode_profile::Phase::ALL
        .iter()
        .map(|phase| {
            let prefix = format!(
                "quipu_episode_phase_seconds_{suffix}{{client=\"{client}\",phase=\"{}\"}} ",
                phase.name()
            );
            rendered
                .lines()
                .find_map(|line| line.strip_prefix(&prefix))
                .map_or(0., |value| value.parse().unwrap())
        })
        .collect()
}

pub(super) fn fixture(size: usize) -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path().join("synthetic.db").to_str().unwrap()).unwrap();
    store.set_base_ns(NS);
    store.resolution_config_mut().enabled = false;
    crate::tool_episode(&mut store, &json!({"name":"repository", "graph":GRAPH,
        "nodes":[{"name":"github.R_repo", "type":"GitHubRepository", "description":"example/project"},
        {"name":"github.WFR_shared", "type":"GitHubWorkflowRun", "description":"example/project workflow_run WFR_shared",
        "properties":{"githubNodeId":"WFR_shared", "githubName":"CI", "commitSha":"a".repeat(40)}}]})).unwrap();
    store.load_shapes("github", SHAPES, TS).unwrap();
    store.shacl_config_mut().validate_on_write = true;
    let graph = store.lookup(GRAPH).unwrap().unwrap();
    let repo = store
        .lookup(&format!("{NS}github.R_repo"))
        .unwrap()
        .unwrap();
    let provenance = store
        .intern("http://www.w3.org/ns/prov#wasGeneratedBy")
        .unwrap();
    let subject = store
        .lookup(&format!("{NS}github.WFR_shared"))
        .unwrap()
        .unwrap();
    let label = store
        .intern("http://www.w3.org/2000/01/rdf-schema#label")
        .unwrap();
    let tx = store.latest_tx_id().unwrap();
    store.conn.execute_batch("BEGIN").unwrap();
    let mut insert = store
        .conn
        .prepare("INSERT INTO facts(e,a,v,g,tx,valid_from,op) VALUES(?1,?2,?3,?4,?5,?6,1)")
        .unwrap();
    for i in 0..size {
        let entity = store.intern(&format!("{NS}history-{i}")).unwrap();
        let (e, a, v) = if i % 10 == 0 {
            (
                if i % 20 == 0 { repo } else { subject },
                provenance,
                Value::Ref(entity),
            )
        } else {
            (
                entity,
                label,
                Value::Str(format!("github.activity.{}", delivery_key(i))),
            )
        };
        insert
            .execute(rusqlite::params![e, a, v.to_bytes(), graph, tx, TS])
            .unwrap();
    }
    drop(insert);
    store.conn.execute_batch("COMMIT").unwrap();
    (dir, store)
}

#[test]
#[ignore = "explicit large synthetic delivery profile"]
#[allow(deprecated)]
fn github_delivery_scale() {
    let size = std::env::var("EPISODE_SCALE_SIZE").map_or(3_000_000, |s| s.parse().unwrap());
    let samples: usize = std::env::var("EPISODE_SCALE_SAMPLES").map_or(50, |s| s.parse().unwrap());
    assert!(samples > 0);
    let (_dir, mut store) = fixture(size);
    store.resolution_config_mut().enabled = true;
    store.resolution_config_mut().strict_mode = false;
    store.resolution_config_mut().cache_labels = true;
    store.prepare_resolution_index().unwrap();
    let mut measured = Vec::new();
    let mut holds = Vec::new();
    let mut batch_phases = [0.; crate::episode_profile::Phase::ALL.len()];
    for n in 0..=samples {
        let payload = reused_subject_episode(n);
        let phases_before = phase_values("github-scale", "sum");
        store.conn.profile(Some(sql_profile));
        let started = Instant::now();
        let prepared = crate::tool_episode_prepare(&store, &payload)
            .unwrap()
            .unwrap();
        let resolution = started.elapsed().as_secs_f64();
        let writer = Instant::now();
        let (result, profile) = crate::episode_profile::observe_episode("github-scale", || {
            let _writer = crate::episode_profile::writer_window();
            store.observe_poststate(|s| crate::tool_episode_commit(s, prepared))
        });
        let held = writer.elapsed().as_secs_f64();
        let elapsed = started.elapsed().as_secs_f64();
        store.conn.profile(None);
        SQL.with(|s| {
            for (sql, elapsed) in s.take() {
                eprintln!("sql_ms={} sql={sql}", elapsed.as_millis());
            }
        });
        let result = result.unwrap();
        assert_eq!(result["outcome"], "created");
        let graph = store.lookup(GRAPH).unwrap().unwrap();
        let run = store
            .lookup(&format!("{NS}github.WFR_shared"))
            .unwrap()
            .unwrap();
        assert!(store.entity_in_graph(run, graph).unwrap());
        assert!(!store.entity_in_graph(run, 0).unwrap());
        let phases = phase_values("github-scale", "sum");
        for ((phase, after), before) in crate::episode_profile::Phase::ALL
            .iter()
            .zip(&phases)
            .zip(phases_before)
        {
            if n > 0 {
                batch_phases[*phase as usize] += after - before;
            }
            println!(
                "github_phase sample={n} phase={} seconds={:.6}",
                phase.name(),
                after - before
            );
        }
        eprintln!(
            "github size={size} sample={n} total_s={elapsed:.6} resolution_s={resolution:.6} writer_s={held:.6} poststate={profile:?}"
        );
        if n > 0 {
            measured.push(elapsed);
            holds.push(held);
        }
    }
    println!(
        "github_summary size={size} mean_total_s={:.6} mean_writer_s={:.6}",
        measured.iter().sum::<f64>() / measured.len() as f64,
        holds.iter().sum::<f64>() / holds.len() as f64
    );
    let total: f64 = measured.iter().sum();
    println!(
        "github_batch records={samples} total_s={total:.6} writer_s={:.6} records_per_second={:.6}",
        holds.iter().sum::<f64>(),
        samples as f64 / total
    );
    for (phase, seconds) in crate::episode_profile::Phase::ALL.iter().zip(batch_phases) {
        println!(
            "github_batch_phase phase={} seconds={seconds:.6}",
            phase.name()
        );
    }
    if let Ok(budget) = std::env::var("EPISODE_SCALE_BUDGET_SECONDS") {
        let budget: f64 = budget.parse().unwrap();
        assert!(budget.is_finite() && budget > 0.);
        assert!(
            total < budget,
            "batch took {total:.6}s; budget is {budget}s"
        );
    }
}

#[test]
fn github_reused_subject_phase_histograms() {
    let (_dir, mut store) = fixture(400);
    store.resolution_config_mut().enabled = true;
    let client = "github-reused-control";
    for n in 0..3 {
        let payload = reused_subject_episode(n);
        assert_eq!(payload["nodes"].as_array().unwrap().len(), 2);
        assert_eq!(payload["edges"].as_array().unwrap().len(), 3);
        let prepared = crate::tool_episode_prepare(&store, &payload)
            .unwrap()
            .unwrap();
        let before = phase_values(client, "sum");
        crate::episode_profile::observe_episode(client, || {
            let _writer = crate::episode_profile::writer_window();
            let result = crate::tool_episode_commit(&mut store, prepared).unwrap();
            assert_eq!(result["outcome"], "created");
        });
        let phases: Vec<_> = phase_values(client, "sum")
            .iter()
            .zip(before)
            .map(|(after, before)| after - before)
            .collect();
        assert!(phases.iter().all(|s| s.is_finite() && *s >= 0.));
        assert!(phases[crate::episode_profile::Phase::Insert as usize] > 0.);
        assert!(phases[crate::episode_profile::Phase::ShaclValidation as usize] > 0.);
        assert!(
            phase_values(client, "count")
                .iter()
                .all(|count| *count == (n + 1) as f64)
        );
    }
    let graph = store.lookup(GRAPH).unwrap().unwrap();
    let subject = store
        .lookup(&format!("{NS}github.WFR_shared"))
        .unwrap()
        .unwrap();
    let provenance = store
        .lookup("http://www.w3.org/ns/prov#wasGeneratedBy")
        .unwrap()
        .unwrap();
    assert!(
        store
            .attribute_history_in_graph(subject, provenance, graph)
            .unwrap()
            .len()
            >= 24
    );
}

#[test]
fn github_delivery_contract() {
    let (_dir, mut store) = fixture(200);
    store.resolution_config_mut().enabled = true;
    let payload = episode(999);
    let prepared = crate::tool_episode_prepare(&store, &payload)
        .unwrap()
        .unwrap();
    let created = crate::tool_episode_commit(&mut store, prepared).unwrap();
    assert_eq!(created["outcome"], "created");
    let graph = store.lookup(GRAPH).unwrap().unwrap();
    for node in payload["nodes"].as_array().unwrap() {
        let id = store
            .lookup(&format!("{NS}{}", node["name"].as_str().unwrap()))
            .unwrap()
            .unwrap();
        assert!(store.entity_in_graph(id, graph).unwrap());
        assert!(!store.entity_in_graph(id, 0).unwrap());
    }
    assert_eq!(
        crate::tool_episode(&mut store, &payload).unwrap()["outcome"],
        "unchanged"
    );
    let mut invalid = episode(1000);
    invalid["nodes"][0]["properties"]["githubStatus"] = json!("invalid");
    assert!(crate::tool_episode(&mut store, &invalid).is_err());
    assert!(
        store
            .lookup(&format!("{NS}github.WFR_1000"))
            .unwrap()
            .is_none()
    );
}
