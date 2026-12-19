use super::*;
use crate::shacl::Validator;

const PREFIX: &str = "@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix ex: <http://ex.test/> .
";

fn plan(shapes: &str) -> FocusReachPlan {
    Validator::from_turtle(&format!("{PREFIX}{shapes}"))
        .unwrap()
        .cardinality_plan()
        .unwrap()
        .focus_reach
        .clone()
}

fn set(items: &[&str]) -> BTreeSet<String> {
    items
        .iter()
        .map(|i| format!("http://ex.test/{i}"))
        .collect()
}

#[test]
fn an_unboundable_shape_only_unbounds_the_focuses_it_targets() {
    // The global plan goes unbounded for every focus when one shape is
    // closed; per focus, only the Closed target's focuses are.
    let plan = plan(
        "ex:Repo1 a sh:NodeShape ; sh:targetClass ex:Repo ;
            sh:property [ sh:path ex:name ; sh:maxCount 1 ] .
         ex:Closed1 a sh:NodeShape ; sh:targetClass ex:Closed ; sh:closed true ;
            sh:property [ sh:path ex:name ] .",
    );
    assert!(plan.bounded);
    let repo = &plan.by_class["http://ex.test/Repo"];
    assert!(repo.bounded);
    assert_eq!(repo.forward, set(&["name"]));
    assert!(!plan.by_class["http://ex.test/Closed"].bounded);
    assert!(plan.shared.bounded);
}

#[test]
fn inverse_sequence_and_comparison_paths_are_recorded() {
    let plan = plan(
        "ex:S a sh:NodeShape ; sh:targetClass ex:C ;
            sh:property [ sh:path [ sh:inversePath ex:leadFor ] ; sh:maxCount 1 ] ;
            sh:property [ sh:path ( ex:a ex:b ) ; sh:minCount 1 ] ;
            sh:property [ sh:path ex:start ; sh:lessThan ex:end ] .",
    );
    let reach = &plan.by_class["http://ex.test/C"];
    assert_eq!(reach.inverse, set(&["leadFor"]));
    assert_eq!(reach.forward, set(&["a", "b", "start", "end"]));
    // ex:b is read from the intermediate node, which may be another focus.
    assert_eq!(plan.shared.forward, set(&["a", "b"]));
}

#[test]
fn value_level_shapes_are_shared_and_node_level_ones_are_not() {
    let plan = plan(
        "ex:Base a sh:NodeShape ; sh:property [ sh:path ex:name ; sh:maxCount 1 ] .
         ex:Lib a sh:NodeShape ; sh:targetClass ex:Library ; sh:node ex:Base ;
            sh:property [ sh:path ex:root ; sh:maxCount 1 ] .
         ex:Act a sh:NodeShape ; sh:targetClass ex:Activity ;
            sh:property [ sh:path ex:about ; sh:node ex:Inner ] .
         ex:Inner a sh:NodeShape ; sh:node ex:Deeper .
         ex:Deeper a sh:NodeShape ; sh:property [ sh:path ex:deep ; sh:maxCount 1 ] .",
    );
    // Shape-level sh:node applies to the same focus.
    assert_eq!(
        plan.by_class["http://ex.test/Library"].forward,
        set(&["name", "root"])
    );
    assert_eq!(
        plan.by_class["http://ex.test/Activity"].forward,
        set(&["about"])
    );
    // The chain behind a property's sh:node is read from the value node.
    assert_eq!(plan.shared.forward, set(&["deep"]));
}

#[test]
fn a_closed_value_shape_unbounds_the_shared_reach() {
    let plan = plan(
        "ex:Act a sh:NodeShape ; sh:targetClass ex:Activity ;
            sh:property [ sh:path ex:about ; sh:node ex:Sealed ] .
         ex:Sealed a sh:NodeShape ; sh:closed true ; sh:property [ sh:path ex:x ] .",
    );
    assert!(!plan.shared.bounded);
}

#[test]
fn targets_are_keyed_by_kind() {
    let plan = plan(
        "ex:A a sh:NodeShape ; sh:targetSubjectsOf ex:owns ;
            sh:property [ sh:path ex:label ; sh:minCount 1 ] .
         ex:B a sh:NodeShape ; sh:targetObjectsOf ex:leadFor ;
            sh:property [ sh:path [ sh:inversePath ex:leadFor ] ; sh:maxCount 1 ] .
         ex:N a sh:NodeShape ; sh:targetNode ex:one ;
            sh:property [ sh:path ex:only ; sh:maxCount 1 ] .",
    );
    assert!(plan.bounded);
    // The target edge itself is loaded so the validator selects the focus.
    assert_eq!(
        plan.by_subjects_of["http://ex.test/owns"].forward,
        set(&["label", "owns"])
    );
    assert_eq!(
        plan.by_objects_of["http://ex.test/leadFor"].inverse,
        set(&["leadFor"])
    );
    assert_eq!(plan.by_node["http://ex.test/one"].forward, set(&["only"]));
}
