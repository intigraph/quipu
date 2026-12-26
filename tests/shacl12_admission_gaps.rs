//! Acceptance tests for two SHACL 1.2 admission gaps, with their controls.
//!
//! The `#[ignore]`d tests state behavior the write gate does not have yet:
//! refusing unknown terms in the SHACL namespace, and refusing an incremental
//! write under a `sh:targetNode` whose targets are computed from the data.
//! When a gap closes, replace its active characterization with the matching
//! ignored acceptance test. The three controls must pass before and after.

#![cfg(feature = "shacl")]

use quipu::shacl_unsupported::FEATURE_REFUSAL;
use quipu::{Error, Store, validate_shapes};
use serde_json::{Value, json};

const AT: &str = "2026-01-01T00:00:00Z";
const PREFIXES: &str = "@prefix sh: <http://www.w3.org/ns/shacl#> .
    @prefix shnex: <http://www.w3.org/ns/shacl-node-expr#> .
    @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
    @prefix ex: <https://example.org/> .\n";

const MEMBER: &str = "ex:root ex:member ex:n .";
const TWO_NAMES: &str = "ex:n ex:name \"a\", \"b\" .";
/// The target is whatever `ex:root ex:member` holds in the data graph.
const DYNAMIC: &str = "[ shnex:pathValues ex:member ; shnex:focusNode ex:root ]";

fn doc(body: &str) -> String {
    format!("{PREFIXES}{body}")
}

fn one_name_for(target: &str) -> String {
    doc(&format!(
        "ex:S a sh:NodeShape ; sh:targetNode {target} ;
         sh:property [ sh:path ex:name ; sh:maxCount 1 ] ."
    ))
}

fn write(store: &mut Store, shapes: &str, data: &str) -> quipu::Result<Value> {
    quipu::tool_knot(
        store,
        &json!({"shapes": shapes, "turtle": doc(data), "timestamp": AT}),
    )
}

fn facts(store: &Store, node: &str) -> usize {
    store
        .lookup(&format!("https://example.org/{node}"))
        .unwrap()
        .map_or(0, |id| store.entity_facts(id).unwrap().len())
}

// --- Unknown terms -------------------------------------------------------

const UNKNOWN_TERMS: [(&str, &str); 4] = [
    // A misspelled constraint: enforced by nobody, reported by nobody.
    (
        "sh:minCout",
        "ex:S a sh:NodeShape ; sh:targetNode ex:n ;
             sh:property [ sh:path ex:name ; sh:minCout 1 ] .",
    ),
    // A misspelled class.
    (
        "sh:NodeShap",
        "ex:S a sh:NodeShap ; sh:targetNode ex:n ; sh:class ex:C .",
    ),
    // Terms with a meaning that the engine does not evaluate.
    (
        "sh:target",
        "ex:S a sh:NodeShape ; sh:target ex:T ; sh:class ex:C .",
    ),
    (
        "sh:conformanceDisallows",
        "ex:S a sh:NodeShape ; sh:targetNode ex:n ; sh:conformanceDisallows sh:Info .",
    ),
];

#[test]
fn unknown_shacl_terms_currently_load_and_validate() {
    let hint = "replace me with the ignored unknown-term acceptance test";
    for (term, body) in UNKNOWN_TERMS {
        let shapes = doc(body);
        let mut store = Store::open_in_memory().unwrap();
        store
            .load_shapes("new", &shapes, AT)
            .unwrap_or_else(|error| panic!("load_shapes rejected {term}: {error}; {hint}"));
        validate_shapes(&shapes, "")
            .unwrap_or_else(|error| panic!("validate_shapes rejected {term}: {error}; {hint}"));
    }
}

#[test]
#[ignore = "known gap: unknown SHACL terms load without a refusal"]
fn unknown_shacl_terms_are_refused_by_name_and_leave_the_registry_unchanged() {
    let supported = doc("ex:Kept a sh:NodeShape ; sh:targetNode ex:n .");
    for (term, body) in UNKNOWN_TERMS {
        let shapes = doc(body);
        let mut store = Store::open_in_memory().unwrap();
        store.load_shapes("kept", &supported, AT).unwrap();
        let before = store.list_shapes().unwrap();
        for name in ["new", "kept"] {
            let error = store
                .load_shapes(name, &shapes, AT)
                .expect_err(term)
                .to_string();
            assert!(error.contains(FEATURE_REFUSAL), "{term}: {error}");
            assert!(error.contains(&format!("uses {term}. ")), "{term}: {error}");
            assert_eq!(store.list_shapes().unwrap(), before, "{term}");
        }
        let error = validate_shapes(&shapes, "").expect_err(term).to_string();
        assert!(error.contains(FEATURE_REFUSAL), "{term}: {error}");
    }
}

#[test]
fn metadata_and_lookalike_terms_load_and_do_not_change_enforcement() {
    for annotation in [
        "ex:S sh:name \"sh:minCout\" ; sh:description \"uses sh:minCout\" .",
        // Draft metadata that the engine's own vocabulary does not list, so an
        // allowlist copied from the engine would refuse it.
        "ex:S sh:codeIdentifier \"s\" ; sh:unit ex:metre ; sh:intent \"why\" ;
         sh:agentInstruction \"note\" .",
        "ex:G a sh:PropertyGroup ; sh:order 1 ; rdfs:label \"group\" .",
        // Only a predicate or class in the SHACL namespace itself is a SHACL term.
        "ex:S ex:minCout 1 ; <http://www.w3.org/ns/shacl-other#minCout> 1 .",
        "ex:S ex:mentions sh:minCout ; rdfs:comment \"http://www.w3.org/ns/shacl#minCout\" .",
    ] {
        let shapes = doc(&format!(
            "ex:S a sh:NodeShape ; sh:targetNode ex:n ;
                 sh:property [ sh:path ex:name ; sh:minCount 1 ] .\n{annotation}"
        ));
        Store::open_in_memory()
            .unwrap()
            .load_shapes("metadata", &shapes, AT)
            .unwrap_or_else(|error| panic!("{annotation}: {error}"));
        for (data, conforms) in [("ex:n ex:name \"a\" .", true), ("ex:n ex:p 1 .", false)] {
            assert_eq!(
                validate_shapes(&shapes, &doc(data)).unwrap().conforms,
                conforms,
                "{annotation}: {data}"
            );
        }
    }
}

// --- Dynamic sh:targetNode -----------------------------------------------

#[test]
fn a_computed_target_node_currently_accepts_split_writes_in_either_order() {
    let shapes = one_name_for(DYNAMIC);
    let hint = "replace me with the ignored computed-target acceptance test";
    for (first, second) in [(MEMBER, TWO_NAMES), (TWO_NAMES, MEMBER)] {
        let mut store = Store::open_in_memory().unwrap();
        for data in [first, second] {
            let response = write(&mut store, &shapes, data)
                .unwrap_or_else(|error| panic!("first {first}, writing {data}: {error}; {hint}"));
            assert_eq!(
                response["conforms"], true,
                "first {first}, writing {data}: {response}; {hint}"
            );
        }

        let id = |term: &str| {
            store
                .lookup(&format!("https://example.org/{term}"))
                .unwrap()
                .unwrap_or_else(|| panic!("first {first}, missing {term}; {hint}"))
        };
        let root = store.entity_facts(id("root")).unwrap();
        let names = store.entity_facts(id("n")).unwrap();
        assert_eq!((root.len(), names.len()), (1, 2), "first {first}; {hint}");
        assert_eq!(root[0].attribute, id("member"), "first {first}; {hint}");
        assert_eq!(
            root[0].value,
            quipu::Value::Ref(id("n")),
            "first {first}; {hint}"
        );
        for name in ["a", "b"] {
            assert!(
                names.iter().any(|fact| fact.attribute == id("name")
                    && fact.value == quipu::Value::Str(name.into())),
                "first {first}, missing name {name}; {hint}"
            );
        }
    }
}

#[test]
#[ignore = "known gap: a computed sh:targetNode is not checked across split writes"]
fn a_computed_target_node_refuses_split_writes_in_either_order() {
    let shapes = one_name_for(DYNAMIC);
    for (first, second) in [(MEMBER, TWO_NAMES), (TWO_NAMES, MEMBER)] {
        let mut store = Store::open_in_memory().unwrap();
        assert_eq!(write(&mut store, &shapes, first).unwrap()["conforms"], true);
        let before = (facts(&store, "root"), facts(&store, "n"));
        let result = write(&mut store, &shapes, second);
        assert!(
            matches!(result, Err(Error::CannotVerify(ref message))
            if message.contains("require a complete graph")),
            "{second}: {result:?}"
        );
        assert_eq!(
            (facts(&store, "root"), facts(&store, "n")),
            before,
            "{second}"
        );
    }
}

#[test]
fn a_computed_target_node_is_enforced_on_one_complete_document() {
    let shapes = one_name_for(DYNAMIC);
    // Neither half violates alone; together they do. That is why a split
    // write cannot be judged from its payload.
    for half in [MEMBER, TWO_NAMES] {
        assert!(validate_shapes(&shapes, &doc(half)).unwrap().conforms);
    }
    let whole = format!("{MEMBER} {TWO_NAMES}");
    let report = validate_shapes(&shapes, &doc(&whole)).unwrap();
    assert!(!report.conforms);
    assert_eq!(report.results[0].focus_node, "https://example.org/n");

    let mut store = Store::open_in_memory().unwrap();
    let refused = write(&mut store, &shapes, &whole).unwrap();
    assert_eq!(refused["conforms"], false, "{refused}");
    assert_eq!((facts(&store, "root"), facts(&store, "n")), (0, 0));

    let mut store = Store::open_in_memory().unwrap();
    let valid = format!("{MEMBER} ex:n ex:name \"a\" .");
    let accepted = write(&mut store, &shapes, &valid).unwrap();
    assert_eq!(accepted["conforms"], true, "{accepted}");
}

#[test]
fn a_constant_target_node_keeps_incremental_writes() {
    let shapes = one_name_for("ex:n");
    let mut store = Store::open_in_memory().unwrap();
    for data in ["ex:n ex:name \"a\" .", "ex:n ex:note \"x\" .", MEMBER] {
        let accepted = write(&mut store, &shapes, data).unwrap();
        assert_eq!(accepted["conforms"], true, "{data}: {accepted}");
    }
    let before = facts(&store, "n");
    let result = write(&mut store, &shapes, "ex:n ex:name \"b\" .");
    assert!(
        matches!(result, Err(Error::ValidationFailed { .. })),
        "{result:?}"
    );
    assert_eq!(facts(&store, "n"), before);
}
