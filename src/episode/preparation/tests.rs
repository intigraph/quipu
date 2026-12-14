//! Freshness and side-effect controls for snapshot admission.
use super::*;
use crate::{Error, tool_episode, tool_episode_commit, tool_episode_prepare, tool_knot};
use serde_json::{Value, json};

const NOW: &str = "2026-12-01T00:00:00Z";
const SHAPES: &str = r#"
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix ex: <https://example.org/> .
ex:Shape a sh:NodeShape ; sh:targetClass ex:Thing ;
 sh:property [ sh:path ex:required ; sh:minCount 1 ] .
"#;

fn store() -> Store {
    let mut store = Store::open_in_memory().unwrap();
    store.set_base_ns("https://example.org/");
    store.resolution_config_mut().enabled = true;
    store
}

fn payload() -> Value {
    json!({"name":"prepared", "graph":"urn:test:destination",
        "nodes":[{"name":"thing", "type":"Thing"}]})
}

fn evaluations() -> usize {
    super::super::refusals::EVALUATIONS.with(std::cell::Cell::get)
}

#[test]
fn unchanged_snapshot_reuses_evaluation_and_defers_refusal_effects() {
    let mut store = store();
    let mut input = payload();
    input["shapes"] = json!(SHAPES);
    let changes = store.conn.total_changes();
    let before = evaluations();
    let plan = tool_episode_prepare(&store, &input).unwrap().unwrap();
    assert_eq!(evaluations(), before + 1);
    assert_eq!(store.conn.total_changes(), changes);
    assert!(store.refusals_by_gate().unwrap().is_empty());
    assert!(store.pending_write_events.borrow().is_empty());
    assert!(matches!(
        tool_episode_commit(&mut store, plan),
        Err(Error::ValidationFailed { violations: 1, .. })
    ));
    assert_eq!(evaluations(), before + 1, "no second pure evaluation");
    assert_eq!(store.refusals_by_gate().unwrap(), vec![("shacl".into(), 1)]);
    assert!(
        store
            .graph_metadata("urn:test:destination")
            .unwrap()
            .is_none()
    );
}

#[test]
fn changed_data_discards_both_stale_acceptance_and_stale_rejection() {
    for repaired_before_prepare in [false, true] {
        let mut store = store();
        store.graph_create("urn:test:destination").unwrap();
        store.load_shapes("required", SHAPES, NOW).unwrap();
        let repair = json!({"turtle":"<https://example.org/thing> <https://example.org/required> 1 .",
            "graph":"urn:test:destination"});
        if repaired_before_prepare {
            tool_knot(&mut store, &repair).unwrap();
        }
        let before = evaluations();
        let plan = tool_episode_prepare(&store, &payload()).unwrap().unwrap();
        if repaired_before_prepare {
            // Remove the context that allowed the prepared payload.
            let graph = store.lookup("urn:test:destination").unwrap().unwrap();
            let entity = store.lookup("https://example.org/thing").unwrap().unwrap();
            let datums = store
                .entity_facts_in_graph(entity, graph)
                .unwrap()
                .into_iter()
                .map(|fact| crate::Datum {
                    entity: fact.entity,
                    attribute: fact.attribute,
                    value: fact.value,
                    valid_from: fact.valid_from,
                    valid_to: None,
                    op: crate::Op::Retract,
                })
                .collect::<Vec<_>>();
            store.shacl_config_mut().validate_on_write = false;
            store
                .transact_to_graph(&datums, NOW, None, None, graph)
                .unwrap();
            store.shacl_config_mut().validate_on_write = true;
        } else {
            tool_knot(&mut store, &repair).unwrap();
        }
        let result = tool_episode_commit(&mut store, plan);
        assert_eq!(result.is_ok(), !repaired_before_prepare);
        assert_eq!(evaluations(), before + 2, "stale plan evaluated again");
    }
}

#[test]
fn changed_shapes_and_validation_policy_are_rechecked() {
    for prepare_with_shapes in [false, true] {
        let mut store = store();
        if prepare_with_shapes {
            store.load_shapes("required", SHAPES, NOW).unwrap();
        }
        let before = evaluations();
        let plan = tool_episode_prepare(&store, &payload()).unwrap().unwrap();
        if prepare_with_shapes {
            store.shacl_config_mut().validate_on_write = false;
        } else {
            store.load_shapes("required", SHAPES, NOW).unwrap();
        }
        assert_eq!(
            tool_episode_commit(&mut store, plan).is_ok(),
            prepare_with_shapes
        );
        assert_eq!(evaluations(), before + 2);
    }
}

#[test]
fn unrelated_write_falls_back_and_idempotency_still_validates() {
    let mut store = store();
    let input = payload();
    let before = evaluations();
    let plan = tool_episode_prepare(&store, &input).unwrap().unwrap();
    tool_knot(&mut store, &json!({"turtle":"<urn:unrelated> <urn:p> 1 ."})).unwrap();
    let created = tool_episode_commit(&mut store, plan).unwrap();
    assert_eq!(created["outcome"], "created");
    assert_eq!(evaluations(), before + 2);
    let before = evaluations();
    let plan = tool_episode_prepare(&store, &input).unwrap().unwrap();
    assert_eq!(
        tool_episode_commit(&mut store, plan).unwrap()["outcome"],
        "unchanged"
    );
    assert_eq!(evaluations(), before + 1);
    store.load_shapes("required", SHAPES, NOW).unwrap();
    let mut malformed_shapes = input;
    malformed_shapes["shapes"] = json!("not valid Turtle");
    assert!(
        tool_episode(&mut store, &malformed_shapes).is_err(),
        "no-op still gated"
    );
}

#[test]
fn namespace_and_store_identity_changes_force_writer_evaluation() {
    let mut original = store();
    let mut other = store();
    let plan = tool_episode_prepare(&original, &payload())
        .unwrap()
        .unwrap();
    let before = evaluations();
    tool_episode_commit(&mut other, plan).unwrap();
    assert_eq!(evaluations(), before + 1);
    let plan = tool_episode_prepare(&original, &payload())
        .unwrap()
        .unwrap();
    original.set_base_ns("https://other.example/");
    let before = evaluations();
    tool_episode_commit(&mut original, plan).unwrap();
    assert_eq!(evaluations(), before + 1);
    assert!(
        original
            .lookup("https://example.org/thing")
            .unwrap()
            .is_none()
    );
    assert!(
        original
            .lookup("https://other.example/thing")
            .unwrap()
            .is_some()
    );
}

#[test]
fn newly_registered_destination_invalidates_even_without_a_fact_transaction() {
    let mut store = store();
    let before = evaluations();
    let plan = tool_episode_prepare(&store, &payload()).unwrap().unwrap();
    assert_eq!(store.latest_tx_id().unwrap(), 0);
    store.graph_create("urn:test:destination").unwrap();
    assert_eq!(store.latest_tx_id().unwrap(), 0);
    tool_episode_commit(&mut store, plan).unwrap();
    assert_eq!(evaluations(), before + 2);
}

#[test]
fn read_only_connection_prepares_without_audit_or_pending_effects() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("prepared.db");
    let path = path.to_str().unwrap();
    let mut writer = Store::open(path).unwrap();
    writer.set_base_ns("https://example.org/");
    writer.resolution_config_mut().enabled = true;
    writer.load_shapes("required", SHAPES, NOW).unwrap();
    let mut reader = Store::open_read_only(path).unwrap();
    reader.adopt_read_config_from(&writer);
    let plan = tool_episode_prepare(&reader, &payload()).unwrap().unwrap();
    assert!(writer.refusals_by_gate().unwrap().is_empty());
    assert!(reader.pending_write_events.borrow().is_empty());
    assert!(
        reader.conn.is_autocommit(),
        "preparation releases its snapshot"
    );
    assert!(tool_episode_commit(&mut writer, plan).is_err());
    assert_eq!(
        writer.refusals_by_gate().unwrap(),
        vec![("shacl".into(), 1)]
    );
}

#[test]
fn pure_preparation_can_pause_while_another_writer_and_reader_complete() {
    use std::sync::{Arc, Mutex, mpsc};
    use std::time::Duration;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("concurrent.db");
    let path = path.to_str().unwrap();
    let mut writer = Store::open(path).unwrap();
    writer.set_base_ns("https://example.org/");
    writer.resolution_config_mut().enabled = true;
    let mut preparing = Store::open_read_only(path).unwrap();
    preparing.adopt_read_config_from(&writer);
    let reading = Store::open_read_only(path).unwrap();
    let writer = Arc::new(Mutex::new(writer));
    let (entered, waiting) = mpsc::channel();
    let (resume, resumed) = mpsc::channel();
    let thread = std::thread::spawn(move || {
        super::super::refusals::BEFORE_EVALUATION.with(|hook| {
            hook.replace(Some(Box::new(move || {
                entered.send(()).unwrap();
                resumed.recv_timeout(Duration::from_secs(10)).unwrap();
            })));
        });
        tool_episode_prepare(&preparing, &payload())
            .unwrap()
            .unwrap()
    });
    waiting.recv_timeout(Duration::from_secs(10)).unwrap();
    let mut guard = writer
        .try_lock()
        .expect("pure preparation owns no writer guard");
    tool_knot(
        &mut guard,
        &json!({"turtle":"<urn:concurrent> <urn:p> 1 ."}),
    )
    .unwrap();
    assert!(
        reading.latest_tx_id().unwrap() > 0,
        "another WAL reader completes"
    );
    drop(guard);
    resume.send(()).unwrap();
    let plan = thread.join().unwrap();
    let before = evaluations();
    tool_episode_commit(&mut writer.lock().unwrap(), plan).unwrap();
    assert_eq!(
        evaluations(),
        before + 1,
        "interleaved write invalidates snapshot"
    );
}

#[test]
fn malformed_properties_keep_the_serial_refusal_without_panicking() {
    let mut store = store();
    let mut input = payload();
    input["nodes"][0]["properties"] = json!({"field":{"value":42,"datatype":"urn:type"}});
    let plan = tool_episode_prepare(&store, &input).unwrap().unwrap();
    let prepared = tool_episode_commit(&mut store, plan)
        .unwrap_err()
        .to_string();
    let serial = tool_episode(&mut store, &input).unwrap_err().to_string();
    assert_eq!(prepared, serial);
    assert_eq!(store.latest_tx_id().unwrap(), 0);
}

#[test]
fn failed_evaluation_is_retried_instead_of_reusing_a_reader_error() {
    let mut store = store();
    let mut input = payload();
    input["shapes"] = json!("not valid Turtle");
    let before = evaluations();
    let plan = tool_episode_prepare(&store, &input).unwrap().unwrap();
    assert_eq!(evaluations(), before + 1);
    let prepared = tool_episode_commit(&mut store, plan)
        .unwrap_err()
        .to_string();
    assert_eq!(evaluations(), before + 2);
    let serial = tool_episode(&mut store, &input).unwrap_err().to_string();
    assert_eq!(prepared, serial);
    assert_eq!(store.latest_tx_id().unwrap(), 0);
    assert!(store.refusals_by_gate().unwrap().is_empty());
    assert!(store.pending_write_events.borrow().is_empty());
}

#[test]
fn changed_reference_dataset_cannot_reuse_root_type_context() {
    let mut store = store();
    let destination = store.graph_create("urn:test:destination").unwrap();
    tool_knot(
        &mut store,
        &json!({"turtle":"<https://example.org/target> a <https://example.org/Other> ."}),
    )
    .unwrap();
    let mut input = payload();
    input["shapes"] = json!(
        r#"
        @prefix sh: <http://www.w3.org/ns/shacl#> .
        @prefix ex: <https://example.org/> .
        ex:S a sh:NodeShape ; sh:targetClass ex:Thing ;
          sh:property [ sh:path ex:related ; sh:class ex:Other ] .
    "#
    );
    input["edges"] = json!([{"source":"thing","target":"target","relation":"related"}]);
    let plan = tool_episode_prepare(&store, &input).unwrap().unwrap();
    let before = evaluations();
    let result = store.with_write_reference_graphs(destination, &[destination], |store| {
        tool_episode_commit(store, plan)
    });
    assert!(matches!(result, Err(Error::ValidationFailed { .. })));
    assert_eq!(evaluations(), before + 1);
}

#[test]
fn snapshot_retractions_still_run_exact_poststate_guards() {
    let mut store = store();
    store.load_shapes("required", SHAPES, NOW).unwrap();
    let mut input = payload();
    input["replace_snapshot"] = json!(true);
    input["nodes"][0]["properties"] = json!({"required":1});
    tool_episode(&mut store, &input).unwrap();
    let tx = store.latest_tx_id().unwrap();
    input["nodes"][0]
        .as_object_mut()
        .unwrap()
        .remove("properties");
    let plan = tool_episode_prepare(&store, &input).unwrap().unwrap();
    assert!(tool_episode_commit(&mut store, plan).is_err());
    assert_eq!(store.latest_tx_id().unwrap(), tx);
    let graph = store.lookup("urn:test:destination").unwrap().unwrap();
    let entity = store.lookup("https://example.org/thing").unwrap().unwrap();
    let required = store
        .lookup("https://example.org/required")
        .unwrap()
        .unwrap();
    assert!(
        store
            .entity_facts_in_graph(entity, graph)
            .unwrap()
            .iter()
            .any(|fact| fact.attribute == required && fact.value == crate::Value::Int(1))
    );
}

#[test]
fn expired_deadline_and_changed_log_epoch_do_not_reuse_a_verdict() {
    let mut store = store();
    let plan = tool_episode_prepare(&store, &payload()).unwrap().unwrap();
    store.mint_log_epoch("test reset").unwrap();
    let before = evaluations();
    tool_episode_commit(&mut store, plan).unwrap();
    assert_eq!(evaluations(), before + 1);
    let plan = tool_episode_prepare(&store, &payload()).unwrap().unwrap();
    let tx = store.latest_tx_id().unwrap();
    let _deadline = crate::time::set_request_deadline(Some(crate::time::Deadline::after_millis(0)));
    assert!(tool_episode_commit(&mut store, plan).is_err());
    assert_eq!(store.latest_tx_id().unwrap(), tx);
    assert!(store.refusals_by_gate().unwrap().is_empty());
}

#[test]
fn http_without_resolution_reuses_only_current_shape_admission() {
    use crate::mcp::tools::prepare_http_episode;
    for inline in [false, true] {
        let mut store = store();
        store.resolution_config_mut().enabled = false;
        let mut input = payload();
        assert!(prepare_http_episode(&store, &input).unwrap().is_none());
        if inline {
            input["shapes"] = json!(SHAPES);
        } else {
            store.load_shapes("required", SHAPES, NOW).unwrap();
        }
        let before = evaluations();
        let plan = prepare_http_episode(&store, &input).unwrap().unwrap();
        assert_eq!(evaluations(), before + 1);
        assert!(store.refusals_by_gate().unwrap().is_empty());
        assert!(matches!(
            tool_episode_commit(&mut store, plan),
            Err(Error::ValidationFailed { violations: 1, .. })
        ));
        assert_eq!(evaluations(), before + 1);
        assert_eq!(store.refusals_by_gate().unwrap(), vec![("shacl".into(), 1)]);

        let plan = prepare_http_episode(&store, &input).unwrap().unwrap();
        store.graph_create("urn:test:destination").unwrap();
        tool_knot(
            &mut store,
            &json!({"turtle":"<https://example.org/thing> <https://example.org/required> 1 .",
            "graph":"urn:test:destination"}),
        )
        .unwrap();
        let result = tool_episode_commit(&mut store, plan).unwrap();
        assert_eq!(result["resolution_hints"], json!([]));
        assert_eq!(evaluations(), before + 3);
    }
}

/// Paired source probe. Same payloads and initial facts, alternating first
/// runner. Excludes HTTP queueing, inference and production shape sets.
#[test]
#[ignore = "explicit paired writer benchmark"]
fn shape_only_writer_benchmark() {
    use super::super::github_scaling_tests::{fixture, phase_values, reused_subject_episode};
    use crate::episode_profile::{Phase, observe_episode, writer_window};
    use std::time::Instant;

    let (_a, mut serial) = fixture(1_000);
    let (_b, mut pooled) = fixture(1_000);
    let mut samples = [Vec::new(), Vec::new()];
    let clients = ["serial-shapes", "prepared-shapes"];
    for n in 0..=200 {
        let input = reused_subject_episode(n);
        for index in [n % 2, 1 - n % 2] {
            let store = if index == 0 { &mut serial } else { &mut pooled };
            let start = Instant::now();
            let plan = (index == 1).then(|| {
                crate::mcp::tools::prepare_http_episode(store, &input)
                    .unwrap()
                    .unwrap()
            });
            let writer = Instant::now();
            let result = observe_episode(clients[index], || {
                let _window = writer_window();
                match plan {
                    Some(plan) => tool_episode_commit(store, plan),
                    None => tool_episode(store, &input),
                }
            });
            let held = writer.elapsed().as_secs_f64();
            let wall = start.elapsed().as_secs_f64();
            assert_eq!(result.unwrap()["outcome"], "created");
            if n > 0 {
                samples[index].push((held, wall));
            }
        }
    }
    for (index, rows) in samples.iter().enumerate() {
        let phase = phase_values(clients[index], "sum");
        assert_eq!(phase[Phase::ShaclWriterPreflight as usize] > 0., index == 0);
        for (label, mut times) in [
            ("writer", rows.iter().map(|pair| pair.0).collect::<Vec<_>>()),
            ("wall", rows.iter().map(|pair| pair.1).collect::<Vec<_>>()),
        ] {
            times.sort_by(f64::total_cmp);
            println!(
                "{} {label} n=200 mean_s={:.6} p50_s={:.6} p95_s={:.6}",
                clients[index],
                times.iter().sum::<f64>() / 200.,
                times[99],
                times[189]
            );
        }
    }
}
