//! Bounded focus context against the full one, write by write.
//!
//! The post-state check narrows each focus's stored facts to the predicates
//! the loaded shapes read. A shape set that reuses a node shape through
//! `sh:node` used to switch that narrowing off. The deployed sets do this, so
//! every delivery loaded the repository's whole fact history. Narrowing is
//! only an optimisation: each write below must get the same verdict and the
//! same violations from both contexts, refusals included.

use super::instrumented_check::FULL_FOCUS_CONTEXT;
use crate::Store;

/// GitHub-like shapes plus a reused node shape: `ex:RepoShape` is targeted
/// and is also reached through `sh:node` from two other shapes.
const SHAPES: &str = "@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix ex: <http://ex.test/> .
ex:RepoShape a sh:NodeShape ; sh:targetClass ex:Repo ;
    sh:property [ sh:path ex:name ; sh:maxCount 1 ] .
ex:LibraryShape a sh:NodeShape ; sh:targetClass ex:Library ;
    sh:node ex:RepoShape ;
    sh:property [ sh:path ex:root ; sh:maxCount 1 ] .
ex:MirrorShape a sh:NodeShape ; sh:targetClass ex:Mirror ;
    sh:node ex:RepoShape .
ex:ActivityShape a sh:NodeShape ; sh:targetClass ex:Activity ;
    sh:property [ sh:path ex:inRepo ; sh:maxCount 1 ; sh:class ex:Repo ] ;
    sh:property [ sh:path ex:status ; sh:maxCount 1 ; sh:in ( \"open\" \"closed\" ) ] ;
    sh:property [ sh:path ex:about ; sh:node ex:RepoShape ] .";

const FAN: usize = 2_000;

/// Writes in order, valid and refused. The repository carries `FAN` facts no
/// shape reads, like a repository named by every delivery.
const CORPUS: &[&str] = &[
    "ex:a1 a ex:Activity ; ex:inRepo ex:r ; ex:status \"open\" .",
    "ex:r ex:topic \"edge only\" .",
    "ex:a2 a ex:Activity ; ex:inRepo ex:r , ex:r2 .",
    "ex:a3 a ex:Activity ; ex:inRepo ex:untyped .",
    "ex:r ex:name \"second\" .",
    "ex:a4 a ex:Activity ; ex:status \"merged\" .",
    "ex:r a ex:Library ; ex:root \"/srv\" .",
    "ex:r ex:root \"/other\" .",
    "ex:m a ex:Mirror ; ex:name \"m1\" , \"m2\" .",
    "ex:m2 a ex:Mirror ; ex:name \"m\" .",
    "ex:a5 a ex:Activity ; ex:about ex:r .",
    "ex:a6 a ex:Activity ; ex:about ex:m2 .",
    "ex:m2 ex:name \"again\" .",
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
    knot(&mut store, "ex:r a ex:Repo ; ex:name \"r\" .").unwrap();
    let fan: String = (0..FAN)
        .map(|i| format!("ex:r ex:generatedBy ex:ep{i} . "))
        .collect();
    knot(&mut store, &fan).unwrap();
    store
}

/// Verdict and violations, without tx ids or timestamps.
fn outcome(result: &crate::Result<serde_json::Value>) -> (bool, Vec<String>) {
    match result {
        Err(crate::Error::ValidationFailed { messages, .. }) => {
            let mut messages = messages.clone();
            messages.sort();
            (false, messages)
        }
        Err(other) => (false, vec![format!("error: {other}")]),
        Ok(report) => {
            let mut issues: Vec<String> = report["issues"]
                .as_array()
                .into_iter()
                .flatten()
                .map(ToString::to_string)
                .collect();
            issues.sort();
            (report["conforms"] != serde_json::Value::Bool(false), issues)
        }
    }
}

fn full<T>(work: impl FnOnce() -> T) -> T {
    FULL_FOCUS_CONTEXT.with(|full| full.set(true));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
    FULL_FOCUS_CONTEXT.with(|full| full.set(false));
    result.unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

#[test]
fn reused_node_shapes_keep_the_focus_context_bounded() {
    let plan = crate::shacl::Validator::from_turtle(SHAPES)
        .unwrap()
        .cardinality_plan()
        .unwrap();
    assert!(plan.subject_context_bounded);
    assert!(plan.subject_predicates.contains("http://ex.test/name"));
    assert!(
        !plan
            .subject_predicates
            .contains("http://ex.test/generatedBy")
    );
}

#[test]
fn bounded_and_full_focus_context_agree_on_every_write() {
    let mut bounded = store();
    let mut complete = full(store);
    let mut refusals = 0;
    for ttl in CORPUS {
        let before = bounded.poststate_profile.check_facts;
        let narrow = knot(&mut bounded, ttl);
        let loaded = bounded.poststate_profile.check_facts - before;
        let wide = full(|| knot(&mut complete, ttl));
        let (conforms, results) = outcome(&narrow);
        assert_eq!(
            (conforms, &results),
            (outcome(&wide).0, &outcome(&wide).1),
            "verdicts differ for {ttl}"
        );
        refusals += usize::from(!conforms);
        assert!(
            loaded < FAN as u64,
            "{ttl} loaded {loaded} context facts; the hot node was not bounded"
        );
    }
    // The corpus exercises refusals from stored values, sh:class, sh:in and
    // a reused sh:node shape, not only conforming writes.
    assert!(refusals >= 6, "only {refusals} refusals in the corpus");
    let before = complete.poststate_profile.check_facts;
    full(|| knot(&mut complete, "ex:r ex:topic \"wide\" .")).unwrap();
    assert!(complete.poststate_profile.check_facts - before > FAN as u64);
}
