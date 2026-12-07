//! Controls for the boundary between evaluation and writer effects.
use super::*;
use serde_json::json;

const NOW: &str = "2026-12-01T00:00:00Z";
const DATA: &str = "<https://example.org/e> a <https://example.org/Thing> .";
const SHAPES: &str = r#"
@prefix sh: <http://www.w3.org/ns/shacl#> .
<https://example.org/Shape> a sh:NodeShape ;
 sh:targetClass <https://example.org/Thing> ;
 sh:property [ sh:path <https://example.org/required> ; sh:minCount 1 ] .
"#;

fn episode(shapes: Option<&str>) -> Episode {
    serde_json::from_value(json!({
        "name": "evaluation-control", "shapes": shapes,
        "nodes": [{"name": "example", "type": "Thing"}]
    }))
    .unwrap()
}

#[test]
fn pure_rejection_has_no_audit_until_applied() {
    let store = Store::open_in_memory_test_ns().unwrap();
    let ep = episode(Some(SHAPES));
    let changes = store.conn.total_changes();
    let evaluation = evaluate(&store, &ep, DATA);
    assert!(evaluation.rejection.is_some());
    assert_eq!(store.conn.total_changes(), changes);
    assert!(store.pending_write_events.borrow().is_empty());
    assert!(store.refusals_by_gate().unwrap().is_empty());
    assert!(matches!(
        evaluation.apply(&store, &ep, NOW),
        Err(Error::ValidationFailed { violations: 1, .. })
    ));
    assert_eq!(store.refusals_by_gate().unwrap(), vec![("shacl".into(), 1)]);
}

#[test]
fn pure_emit_has_no_pending_event_until_applied() {
    let mut store = Store::open_in_memory_test_ns().unwrap();
    let shapes = SHAPES.replace(
        "a sh:NodeShape ;",
        "a sh:NodeShape ; <http://quipu.dev/ns#onViolation> \"emit\" ;",
    );
    store.load_shapes("advisory", &shapes, NOW).unwrap();
    let ep = episode(None);
    let changes = store.conn.total_changes();
    let evaluation = evaluate(&store, &ep, DATA);
    assert!(evaluation.rejection.is_none());
    assert_eq!(evaluation.emit.as_ref().unwrap().results.len(), 1);
    assert_eq!(store.conn.total_changes(), changes);
    assert!(store.pending_write_events.borrow().is_empty());
    evaluation.apply(&store, &ep, NOW).unwrap();
    assert_eq!(store.pending_write_events.borrow().len(), 1);
    assert!(store.refusals_by_gate().unwrap().is_empty());
}

#[test]
fn request_rejection_precedes_stored_emit() {
    let mut store = Store::open_in_memory_test_ns().unwrap();
    let shapes = SHAPES.replace(
        "a sh:NodeShape ;",
        "a sh:NodeShape ; <http://quipu.dev/ns#onViolation> \"emit\" ;",
    );
    store.load_shapes("later", &shapes, NOW).unwrap();
    let ep = episode(Some(SHAPES));
    let evaluation = evaluate(&store, &ep, DATA);
    assert!(evaluation.rejection.is_some());
    assert!(evaluation.emit.is_none());
    assert!(store.refusals_by_gate().unwrap().is_empty());
}

#[test]
fn debt_admission_is_returned_without_queuing_an_event() {
    let mut store = Store::open_in_memory_test_ns().unwrap();
    crate::tool_knot(&mut store, &json!({"turtle": DATA})).unwrap();
    let ep = episode(Some(SHAPES));
    let changes = store.conn.total_changes();
    let evaluation = evaluate(&store, &ep, DATA);
    assert!(evaluation.error.is_none());
    assert!(evaluation.rejection.is_none());
    assert_eq!(evaluation.events.len(), 1);
    assert_eq!(evaluation.events[0].event_type, "shacl.debt_admitted");
    assert!(store.pending_write_events.borrow().is_empty());
    assert_eq!(store.conn.total_changes(), changes);
    evaluation.apply(&store, &ep, NOW).unwrap();
    assert_eq!(store.pending_write_events.borrow().len(), 1);
}
