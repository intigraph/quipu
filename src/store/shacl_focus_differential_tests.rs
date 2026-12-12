//! Per-focus SHACL context against the full one, write by write.
//!
//! The post-state check loads, per focus, only what the shapes selecting that
//! focus read. Narrowing is only an optimisation: every write below must get
//! the same verdict and the same violations under per-focus, global-plan and
//! full focus context, refusals included. The shape set carries a closed
//! shape on a class the hot repository does not have until late in the
//! corpus, which makes the GLOBAL plan load every focus in full (as the
//! deployed sets do), while per-focus narrowing still bounds the repository.
//!
//! SHACL-SPARQL never reaches this plan: quipu refuses `sh:sparql` shapes at
//! load (`the_sparql_constraint_is_refused_before_planning`). The plan still
//! treats it as unboundable, like `sh:closed`, which the corpus exercises.

use crate::Store;
use crate::store::shacl_focus_context::{FocusMode, with_focus_mode};

const SHAPES: &str = "@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix ex: <http://ex.test/> .
ex:RepoShape a sh:NodeShape ; sh:targetClass ex:Repo ;
    sh:property [ sh:path ex:name ; sh:maxCount 1 ] .
ex:LibraryShape a sh:NodeShape ; sh:targetClass ex:Library ;
    sh:node ex:RepoShape ;
    sh:property [ sh:path ex:root ; sh:maxCount 1 ] .
ex:ActivityShape a sh:NodeShape ; sh:targetClass ex:Activity ;
    sh:property [ sh:path ex:inRepo ; sh:maxCount 1 ; sh:class ex:Repo ] ;
    sh:property [ sh:path ex:status ; sh:maxCount 1 ; sh:in ( \"open\" \"closed\" ) ] ;
    sh:property [ sh:path ex:about ; sh:node ex:AboutShape ] .
ex:AboutShape a sh:NodeShape ; sh:node ex:NamedShape .
ex:NamedShape a sh:NodeShape ;
    sh:property [ sh:path ex:title ; sh:maxCount 1 ; sh:datatype <http://www.w3.org/2001/XMLSchema#string> ] .
ex:KeeperShape a sh:NodeShape ; sh:targetObjectsOf ex:leadFor ;
    sh:property [ sh:path [ sh:inversePath ex:leadFor ] ; sh:maxCount 1 ] .
ex:AuditShape a sh:NodeShape ; sh:targetClass ex:Audited ;
    sh:property [ sh:path ex:auditor ; sh:maxCount 1 ; sh:disjoint ex:reviewer ] .
ex:SealedShape a sh:NodeShape ; sh:targetClass ex:Sealed ; sh:closed true ;
    sh:ignoredProperties ( <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> ) ;
    sh:property [ sh:path ex:name ; sh:maxCount 1 ] .";

const FAN: usize = 2_000;

/// Writes in order, valid and refused. `ex:r` carries `FAN` provenance facts
/// no shape reads and `FAN` incoming `ex:inRepo` edges, like a repository
/// named by every delivery.
const CORPUS: &[&str] = &[
    "ex:a1 a ex:Activity ; ex:inRepo ex:r ; ex:status \"open\" .",
    "ex:r ex:topic \"edge only\" .",
    // maxCount on a constrained predicate, and sh:class.
    "ex:a2 a ex:Activity ; ex:inRepo ex:r , ex:r2 .",
    "ex:a3 a ex:Activity ; ex:inRepo ex:untyped .",
    "ex:r ex:name \"second\" .",
    "ex:a4 a ex:Activity ; ex:status \"merged\" .",
    // Shape-level sh:node reuse.
    "ex:r a ex:Library ; ex:root \"/srv\" .",
    "ex:r ex:root \"/other\" .",
    // sh:node chains on a value node.
    "ex:t1 ex:title \"one\" .",
    "ex:a5 a ex:Activity ; ex:about ex:t1 .",
    "ex:a6 a ex:Activity ; ex:about ex:t2 . ex:t2 ex:title \"a\" , \"b\" .",
    "ex:t1 ex:title \"again\" .",
    "ex:a7 a ex:Activity ; ex:about ex:r .",
    // Inverse-path maxCount on a sh:targetObjectsOf focus.
    "ex:lead1 ex:leadFor ex:k1 .",
    "ex:lead2 ex:leadFor ex:k1 .",
    "ex:lead3 ex:leadFor ex:r .",
    "ex:lead4 ex:leadFor ex:r .",
    // A comparison reads a second predicate of the same focus.
    "ex:au a ex:Audited ; ex:auditor ex:x .",
    "ex:au ex:reviewer ex:x .",
    "ex:au ex:auditor ex:y .",
    // Closed shape: falls back to its full context.
    "ex:se a ex:Sealed ; ex:name \"n\" .",
    "ex:se ex:extra \"e\" .",
    "ex:se ex:name \"m\" .",
    // The hot repository itself selected by the closed shape: full context.
    "ex:r a ex:Sealed .",
    "ex:a1 ex:status \"closed\" .",
];

fn knot(store: &mut Store, ttl: &str) -> crate::Result<serde_json::Value> {
    crate::tool_knot(
        store,
        &serde_json::json!({"turtle": format!("@prefix ex: <http://ex.test/> . {ttl}"),
                            "timestamp": "2026-12-08T00:00:00Z"}),
    )
}

fn store() -> Store {
    let mut store = Store::open_in_memory().unwrap();
    store
        .load_shapes("focus-diff", SHAPES, "2026-12-08T00:00:00Z")
        .unwrap();
    knot(
        &mut store,
        "ex:r a ex:Repo ; ex:name \"r\" . ex:r2 a ex:Repo .",
    )
    .unwrap();
    let fan: String = (0..FAN)
        .map(|i| format!("ex:r ex:generatedBy ex:ep{i} . ex:d{i} ex:inRepo ex:r . "))
        .collect();
    knot(&mut store, &fan).unwrap();
    store
}

/// A violation message with its blank-node labels renamed by first
/// appearance (`_:b0`, `_:b1`, ...). Labels are minted per run, so two
/// contexts that report the same violation name its blank nodes differently;
/// which blank nodes are the same one, and everything else, still compares.
fn canonical_bnodes(message: &str) -> String {
    let label = regex::Regex::new(r"_:[A-Za-z0-9_-]+").unwrap();
    let mut seen: Vec<String> = Vec::new();
    label
        .replace_all(message, |m: &regex::Captures| {
            let found = m[0].to_string();
            let n = seen.iter().position(|s| *s == found).unwrap_or_else(|| {
                seen.push(found);
                seen.len() - 1
            });
            format!("_:b{n}")
        })
        .into_owned()
}

/// Verdict and violations, without tx ids, timestamps or blank-node labels.
fn outcome(result: &crate::Result<serde_json::Value>) -> (bool, Vec<String>) {
    match result {
        Err(crate::Error::ValidationFailed { messages, .. }) => {
            let mut messages: Vec<String> = messages.iter().map(|m| canonical_bnodes(m)).collect();
            messages.sort();
            (false, messages)
        }
        Err(other) => (false, vec![format!("error: {other}")]),
        Ok(report) => {
            let mut issues: Vec<String> = report["issues"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|issue| canonical_bnodes(&issue.to_string()))
                .collect();
            issues.sort();
            (report["conforms"] != serde_json::Value::Bool(false), issues)
        }
    }
}

#[test]
fn blank_node_labels_do_not_decide_agreement_but_real_differences_do() {
    let refused = |messages: &[&str]| {
        outcome(&Err(crate::Error::ValidationFailed {
            violations: messages.len(),
            messages: messages.iter().map(ToString::to_string).collect(),
        }))
    };
    // The #1607 CI flake: one violation, two runs, different minted labels.
    let a = refused(&[
        "ex:RepoShape: _:bb686137 has no ex:owner",
        "ex:S: _:bb686137 -> _:c01",
    ]);
    let b = refused(&[
        "ex:S: _:abe5ca62 -> _:f9e2",
        "ex:RepoShape: _:abe5ca62 has no ex:owner",
    ]);
    assert_eq!(a, b);
    // A different shape, path or text is still a disagreement.
    assert_ne!(
        a,
        refused(&["ex:OtherShape: _:x has no ex:owner", "ex:S: _:x -> _:y"])
    );
    assert_ne!(
        a,
        refused(&["ex:RepoShape: _:x has no ex:name", "ex:S: _:x -> _:y"])
    );
    // So is which blank nodes are the same one: _:x -> _:x is not _:x -> _:y.
    assert_ne!(
        refused(&["ex:S: _:p -> _:q"]),
        refused(&["ex:S: _:p -> _:p"])
    );
    // And the verdict and the number of violations.
    assert_ne!(a, refused(&["ex:RepoShape: _:x has no ex:owner"]));
    let admitted = outcome(&Ok(serde_json::json!({"conforms": true, "issues": []})));
    assert_ne!(a, admitted);
}

#[test]
fn per_focus_global_and_full_context_agree_on_every_write() {
    let mut narrow = store();
    let mut global = with_focus_mode(FocusMode::Global, store);
    let mut full = with_focus_mode(FocusMode::Full, store);
    let mut refusals = 0;
    for ttl in CORPUS {
        let expected = outcome(&with_focus_mode(FocusMode::Full, || knot(&mut full, ttl)));
        let from_global = outcome(&with_focus_mode(FocusMode::Global, || {
            knot(&mut global, ttl)
        }));
        let actual = outcome(&knot(&mut narrow, ttl));
        assert_eq!(
            actual, expected,
            "per-focus and full context disagree on {ttl}"
        );
        assert_eq!(
            from_global, expected,
            "global and full context disagree on {ttl}"
        );
        refusals += usize::from(!expected.0);
    }
    // The corpus must exercise refusals, not only admissions.
    assert!(refusals >= 8, "only {refusals} refusals in the corpus");
}

#[test]
fn the_hot_repository_loads_only_what_its_shapes_read() {
    let mut narrow = store();
    let mut full = with_focus_mode(FocusMode::Full, store);
    let write = "ex:a9 a ex:Activity ; ex:inRepo ex:r . ex:r ex:generatedBy ex:new .";
    narrow.take_poststate_profile();
    full.take_poststate_profile();
    knot(&mut narrow, write).unwrap();
    with_focus_mode(FocusMode::Full, || knot(&mut full, write)).unwrap();
    let narrow_facts = narrow.take_poststate_profile().check_facts;
    let full_facts = full.take_poststate_profile().check_facts;
    // Full context carries every provenance fact of the repository.
    assert!(full_facts > FAN as u64, "full context: {full_facts} facts");
    assert!(narrow_facts < 50, "per-focus context: {narrow_facts} facts");
}

#[test]
fn the_closed_shape_still_unbounds_the_global_plan() {
    // Guards the premise of the tests above: the global plan cannot narrow.
    let plan = crate::shacl::Validator::from_turtle(SHAPES)
        .unwrap()
        .cardinality_plan()
        .unwrap();
    assert!(!plan.subject_context_bounded);
    assert!(plan.focus_reach.bounded);
}

#[test]
fn the_sparql_constraint_is_refused_before_planning() {
    let shapes = "@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix ex: <http://ex.test/> .
ex:S a sh:NodeShape ; sh:targetClass ex:C ;
    sh:sparql [ sh:select \"SELECT $this WHERE { $this ex:p ?o }\" ] .";
    let mut store = Store::open_in_memory().unwrap();
    assert!(
        store
            .load_shapes("sparql", shapes, "2026-12-08T00:00:00Z")
            .is_err()
    );
    assert!(crate::shacl::Validator::from_turtle(shapes).is_err());
}
