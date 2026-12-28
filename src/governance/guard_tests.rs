//! Tests for the write-path policy guard. Kept in a separate file so the
//! production `guard.rs` stays under the file-size limit (this file is
//! exempt as a `*tests.rs`); wired via `#[path]` from `guard.rs`.

use crate::error::Error;
use crate::namespace::{DEFAULT_BASE_NS, RDF_TYPE};
use crate::sparql::{self, QueryResult};
use crate::store::{Datum, Store};
use crate::types::{Op, Value};

const TS: &str = "2026-01-01T00:00:00Z";
const RDFS_LABEL: &str = "http://www.w3.org/2000/01/rdf-schema#label";
const DOC_TYPE: &str = "http://ex/Doc";
const NOTE_TYPE: &str = "http://ex/Note";
/// A `deny` claim: the target must carry an `rdfs:label`.
const REQUIRE_LABEL: &str = "ASK { $target <http://www.w3.org/2000/01/rdf-schema#label> ?l }";

fn assert_datum(store: &Store, s: &str, p: &str, v: Value) -> Datum {
    Datum {
        entity: store.intern(s).unwrap(),
        attribute: store.intern(p).unwrap(),
        value: v,
        valid_from: TS.to_string(),
        valid_to: None,
        op: Op::Assert,
    }
}

fn type_ref(store: &Store, type_iri: &str) -> Value {
    Value::Ref(store.intern(type_iri).unwrap())
}

fn retract_datum(store: &Store, s: &str, p: &str, v: Value) -> Datum {
    Datum {
        entity: store.intern(s).unwrap(),
        attribute: store.intern(p).unwrap(),
        value: v,
        valid_from: TS.to_string(),
        valid_to: None,
        op: Op::Retract,
    }
}

/// Define an action-boundary policy with the given `effect`: entities of
/// `target_type` must satisfy `claim`.
fn define_policy_with_effect(
    store: &mut Store,
    policy_iri: &str,
    target_type: &str,
    claim: &str,
    effect: &str,
) {
    let datums = policy_datums(store, policy_iri, target_type, claim, effect);
    store.transact(&datums, TS, None, None).unwrap();
}

fn policy_datums(
    store: &Store,
    policy_iri: &str,
    target_type: &str,
    claim: &str,
    effect: &str,
) -> Vec<Datum> {
    let policy_class = format!("{DEFAULT_BASE_NS}Policy");
    vec![
        assert_datum(store, policy_iri, RDF_TYPE, type_ref(store, &policy_class)),
        assert_datum(
            store,
            policy_iri,
            &format!("{DEFAULT_BASE_NS}targets"),
            Value::Str(target_type.to_string()),
        ),
        assert_datum(
            store,
            policy_iri,
            &format!("{DEFAULT_BASE_NS}claim"),
            Value::Str(claim.to_string()),
        ),
        assert_datum(
            store,
            policy_iri,
            &format!("{DEFAULT_BASE_NS}boundary"),
            Value::Str("action".to_string()),
        ),
        assert_datum(
            store,
            policy_iri,
            &format!("{DEFAULT_BASE_NS}effect"),
            Value::Str(effect.to_string()),
        ),
    ]
}

/// Define an action-boundary `deny` policy.
fn define_policy(store: &mut Store, policy_iri: &str, target_type: &str, claim: &str) {
    define_policy_with_effect(store, policy_iri, target_type, claim, "deny");
}

fn ask(store: &Store, q: &str) -> bool {
    matches!(sparql::query(store, q).unwrap(), QueryResult::Ask(true))
}

fn has_any_fact(store: &Store, subject: &str) -> bool {
    ask(store, &format!("ASK {{ <{subject}> ?p ?o }}"))
}

#[test]
fn deny_blocks_noncompliant_write() {
    let mut store = Store::open_in_memory_test_ns().unwrap();
    store.governance_config_mut().enforce_on_write = true;
    define_policy(&mut store, "http://ex/P1", DOC_TYPE, REQUIRE_LABEL);

    // A Doc with no label violates the deny policy.
    let bad = vec![assert_datum(
        &store,
        "http://ex/d1",
        RDF_TYPE,
        type_ref(&store, DOC_TYPE),
    )];
    let err = store.transact(&bad, TS, None, None);
    assert!(
        matches!(err, Err(Error::PolicyDenied(_))),
        "expected policy denial, got {err:?}"
    );
    assert!(
        !has_any_fact(&store, "http://ex/d1"),
        "a denied write must leave the store byte-identical (no facts)"
    );

    // A Doc WITH a label, staged in one txn, satisfies the claim.
    let good = vec![
        assert_datum(&store, "http://ex/d2", RDF_TYPE, type_ref(&store, DOC_TYPE)),
        assert_datum(&store, "http://ex/d2", RDFS_LABEL, Value::Str("hi".into())),
    ];
    store
        .transact(&good, TS, None, None)
        .expect("a compliant write passes the gate");
    assert!(has_any_fact(&store, "http://ex/d2"));
}

#[test]
fn require_approval_blocks_fail_closed() {
    let mut store = Store::open_in_memory_test_ns().unwrap();
    store.governance_config_mut().enforce_on_write = true;
    // A require-approval policy must not pass silently — the write is
    // refused because this seam cannot grant the approval.
    define_policy_with_effect(
        &mut store,
        "http://ex/PA",
        DOC_TYPE,
        REQUIRE_LABEL,
        "require-approval",
    );

    let bad = vec![assert_datum(
        &store,
        "http://ex/d1",
        RDF_TYPE,
        type_ref(&store, DOC_TYPE),
    )];
    let err = store.transact(&bad, TS, None, None);
    assert!(
        matches!(err, Err(Error::PolicyDenied(_))),
        "require-approval must fail closed, got {err:?}"
    );
    assert!(!has_any_fact(&store, "http://ex/d1"));
}

#[test]
fn advisory_effects_do_not_block() {
    let mut store = Store::open_in_memory_test_ns().unwrap();
    store.governance_config_mut().enforce_on_write = true;
    // A `warn` policy is advisory — a non-compliant write still lands.
    define_policy_with_effect(&mut store, "http://ex/PW", DOC_TYPE, REQUIRE_LABEL, "warn");

    let bad = vec![assert_datum(
        &store,
        "http://ex/d1",
        RDF_TYPE,
        type_ref(&store, DOC_TYPE),
    )];
    store
        .transact(&bad, TS, None, None)
        .expect("an advisory `warn` policy never blocks");
    assert!(has_any_fact(&store, "http://ex/d1"));
}

#[test]
fn retracting_a_required_fact_is_denied() {
    let mut store = Store::open_in_memory_test_ns().unwrap();
    store.governance_config_mut().enforce_on_write = true;
    define_policy(&mut store, "http://ex/P1", DOC_TYPE, REQUIRE_LABEL);

    // A compliant Doc with a label.
    let good = vec![
        assert_datum(&store, "http://ex/d1", RDF_TYPE, type_ref(&store, DOC_TYPE)),
        assert_datum(&store, "http://ex/d1", RDFS_LABEL, Value::Str("hi".into())),
    ];
    store.transact(&good, TS, None, None).unwrap();

    // Retracting the label leaves the Doc non-compliant → denied, and the
    // label survives the rollback.
    let strip = vec![retract_datum(
        &store,
        "http://ex/d1",
        RDFS_LABEL,
        Value::Str("hi".into()),
    )];
    let err = store.transact(&strip, TS, None, None);
    assert!(
        matches!(err, Err(Error::PolicyDenied(_))),
        "a retraction that violates a policy must be denied, got {err:?}"
    );
    assert!(
        ask(
            &store,
            "ASK { <http://ex/d1> <http://www.w3.org/2000/01/rdf-schema#label> ?l }"
        ),
        "the required fact must survive the rolled-back retraction"
    );
}

#[test]
fn unrelated_edit_of_a_compliant_entity_passes() {
    let mut store = Store::open_in_memory_test_ns().unwrap();
    store.governance_config_mut().enforce_on_write = true;
    define_policy(&mut store, "http://ex/P1", DOC_TYPE, REQUIRE_LABEL);

    let good = vec![
        assert_datum(&store, "http://ex/d1", RDF_TYPE, type_ref(&store, DOC_TYPE)),
        assert_datum(&store, "http://ex/d1", RDFS_LABEL, Value::Str("hi".into())),
    ];
    store.transact(&good, TS, None, None).unwrap();

    // Editing an unrelated property leaves the label intact → still compliant.
    let edit = vec![assert_datum(
        &store,
        "http://ex/d1",
        "http://ex/color",
        Value::Str("red".into()),
    )];
    store
        .transact(&edit, TS, None, None)
        .expect("an edit that keeps the entity compliant is not blocked");
    assert!(ask(&store, "ASK { <http://ex/d1> <http://ex/color> ?c }"));
}

#[test]
fn enforcement_off_is_a_noop() {
    let mut store = Store::open_in_memory_test_ns().unwrap();
    store.governance_config_mut().enforce_on_write = false;
    define_policy(&mut store, "http://ex/P1", DOC_TYPE, REQUIRE_LABEL);

    // The same non-compliant write succeeds when enforcement is disabled.
    let bad = vec![assert_datum(
        &store,
        "http://ex/d1",
        RDF_TYPE,
        type_ref(&store, DOC_TYPE),
    )];
    store
        .transact(&bad, TS, None, None)
        .expect("no enforcement → write is not gated");
    assert!(has_any_fact(&store, "http://ex/d1"));
}

#[test]
fn ungoverned_type_is_not_checked() {
    let mut store = Store::open_in_memory_test_ns().unwrap();
    store.governance_config_mut().enforce_on_write = true;
    define_policy(&mut store, "http://ex/P1", DOC_TYPE, REQUIRE_LABEL);

    // A Note has no policy targeting it — the pre-filter skips it entirely.
    let note = vec![assert_datum(
        &store,
        "http://ex/n1",
        RDF_TYPE,
        type_ref(&store, NOTE_TYPE),
    )];
    store
        .transact(&note, TS, None, None)
        .expect("a write touching no governed type is not gated");
    assert!(has_any_fact(&store, "http://ex/n1"));
}

#[test]
fn registry_invalidated_when_a_policy_is_added() {
    let mut store = Store::open_in_memory_test_ns().unwrap();
    store.governance_config_mut().enforce_on_write = true;

    // First enforced write builds an (empty) registry and caches it.
    let n1 = vec![assert_datum(
        &store,
        "http://ex/n1",
        RDF_TYPE,
        type_ref(&store, NOTE_TYPE),
    )];
    store.transact(&n1, TS, None, None).unwrap();

    // Add a policy governing Note — this must invalidate the cache.
    define_policy(&mut store, "http://ex/P2", NOTE_TYPE, REQUIRE_LABEL);

    // A new non-compliant Note is now denied (registry was rebuilt).
    let n2 = vec![assert_datum(
        &store,
        "http://ex/n2",
        RDF_TYPE,
        type_ref(&store, NOTE_TYPE),
    )];
    let err = store.transact(&n2, TS, None, None);
    assert!(
        matches!(err, Err(Error::PolicyDenied(_))),
        "a newly-added policy must be honored on the next write, got {err:?}"
    );
}

#[test]
fn a_refusal_under_an_exemplar_carrying_policy_cites_the_exemplar() {
    // Policy-by-example provenance (docs/design/policy-by-example.md): a rule
    // drafted from a motivating case must explain its refusals BY that case, so
    // the refused party reads why the rule exists rather than only that it
    // fired. The citation rides the compiled registry — no per-denial lookup.
    let exemplar = "http://ex/verdict_the_motivating_edit";
    let mut store = Store::open_in_memory_test_ns().unwrap();
    store.governance_config_mut().enforce_on_write = true;
    define_policy(&mut store, "http://ex/P1", DOC_TYPE, REQUIRE_LABEL);
    let link = vec![assert_datum(
        &store,
        "http://ex/P1",
        &format!("{DEFAULT_BASE_NS}exemplar"),
        Value::Str(exemplar.into()),
    )];
    store.transact(&link, TS, None, None).unwrap();

    let bad = vec![assert_datum(
        &store,
        "http://ex/d1",
        RDF_TYPE,
        type_ref(&store, DOC_TYPE),
    )];
    let Err(Error::PolicyDenied(msg)) = store.transact(&bad, TS, None, None) else {
        panic!("the non-compliant write must still be denied");
    };
    assert!(
        msg.contains(exemplar) && msg.contains("motivating case"),
        "the refusal must cite the exemplar by IRI: {msg}"
    );
}

#[test]
fn a_refusal_under_a_hand_authored_policy_cites_nothing() {
    // The paired green case: no exemplar, no citation — an empty suffix, never
    // a placeholder. Citing an absent motivating case would be forged
    // provenance in the message channel.
    let mut store = Store::open_in_memory_test_ns().unwrap();
    store.governance_config_mut().enforce_on_write = true;
    define_policy(&mut store, "http://ex/P1", DOC_TYPE, REQUIRE_LABEL);
    let bad = vec![assert_datum(
        &store,
        "http://ex/d1",
        RDF_TYPE,
        type_ref(&store, DOC_TYPE),
    )];
    let Err(Error::PolicyDenied(msg)) = store.transact(&bad, TS, None, None) else {
        panic!("the non-compliant write must be denied");
    };
    assert!(
        !msg.contains("motivating case") && !msg.contains("exemplar"),
        "no exemplar, no citation: {msg}"
    );
}

#[test]
fn adding_an_exemplar_invalidates_the_cached_registry() {
    // The citation must not stay invisible until an unrelated policy write
    // rebuilds the cache: aegis:exemplar is in the is_governance_write list,
    // and this is the observable consequence.
    let exemplar = "http://ex/verdict_late_link";
    let mut store = Store::open_in_memory_test_ns().unwrap();
    store.governance_config_mut().enforce_on_write = true;
    define_policy(&mut store, "http://ex/P1", DOC_TYPE, REQUIRE_LABEL);

    // Prime the cache with a refusal that carries no citation yet.
    let bad =
        |store: &Store, s: &str| vec![assert_datum(store, s, RDF_TYPE, type_ref(store, DOC_TYPE))];
    let Err(Error::PolicyDenied(first)) =
        store.transact(&bad(&store, "http://ex/d1"), TS, None, None)
    else {
        panic!("first write must be denied");
    };
    assert!(!first.contains(exemplar));

    // Link the exemplar; the NEXT refusal must cite it.
    let link = vec![assert_datum(
        &store,
        "http://ex/P1",
        &format!("{DEFAULT_BASE_NS}exemplar"),
        Value::Str(exemplar.into()),
    )];
    store.transact(&link, TS, None, None).unwrap();
    let Err(Error::PolicyDenied(second)) =
        store.transact(&bad(&store, "http://ex/d2"), TS, None, None)
    else {
        panic!("second write must be denied");
    };
    assert!(
        second.contains(exemplar),
        "the citation must appear on the write AFTER the linkage landed: {second}"
    );
}

#[test]
fn moved_permissions_refuse_stale_policy_evidence() {
    let mut store = Store::open_in_memory_test_ns().unwrap();
    let graph = store.graph_create("urn:evidence").unwrap();
    let evidence = assert_datum(&store, "urn:doc", RDFS_LABEL, Value::Str("stale".into()));
    store
        .transact_to_graph(&[evidence], TS, None, None, graph)
        .unwrap();
    let claim = "ASK { GRAPH <urn:evidence> { $target ?p ?v } }";
    define_policy(&mut store, "urn:gate", DOC_TYPE, claim);
    define_policy(&mut store, "urn:local", NOTE_TYPE, REQUIRE_LABEL);
    store.governance_config_mut().enforce_on_write = true;
    assert!(ask(&store, &claim.replace("$target", "<urn:doc>")));
    let note = assert_datum(&store, "urn:note", RDF_TYPE, type_ref(&store, NOTE_TYPE));
    let denied = store
        .transact(std::slice::from_ref(&note), TS, None, None)
        .unwrap_err();
    assert_eq!(
        denied.to_string(),
        "policy denied: 'urn:note' blocked by policy 'urn:local' (effect 'deny', target type 'http://ex/Note'): claim unsatisfied."
    );
    store.fence_routed_graph("urn:evidence", 1, 1).unwrap();
    let doc = assert_datum(&store, "urn:doc", RDF_TYPE, type_ref(&store, DOC_TYPE));
    let err = store.transact(&[doc], TS, None, None).unwrap_err();
    assert!(
        matches!(&err,Error::GraphMoved{graph,..} if graph=="urn:evidence"),
        "{err}"
    );
    assert!(err.to_string().contains("urn:gate"));
    assert!(!has_any_fact(&store, "urn:doc"));
    assert_eq!(
        store
            .transact(std::slice::from_ref(&note), TS, None, None)
            .unwrap_err()
            .to_string(),
        denied.to_string()
    );
    let label = assert_datum(&store, "urn:note", RDFS_LABEL, Value::Str("ok".into()));
    store.transact(&[note, label], TS, None, None).unwrap();
}

#[test]
fn moved_permissions_refuse_an_empty_evidence_probe() {
    let mut store = Store::open_in_memory_test_ns().unwrap();
    store.graph_create("urn:evidence").unwrap();
    define_policy(&mut store, "urn:gate", DOC_TYPE, REQUIRE_LABEL);
    let probe = assert_datum(
        &store,
        "urn:gate",
        &format!("{DEFAULT_BASE_NS}evidenceProbe"),
        Value::Str("ASK FROM <urn:evidence> { $target ?p ?v }".into()),
    );
    store.transact(&[probe], TS, None, None).unwrap();
    store.governance_config_mut().enforce_on_write = true;
    store.set_moved_graphs(vec!["urn:evidence".into()]);
    let doc = assert_datum(&store, "urn:doc", RDF_TYPE, type_ref(&store, DOC_TYPE));
    let err = store.transact(&[doc], TS, None, None).unwrap_err();
    assert!(
        matches!(&err, Error::GraphMoved { graph, .. } if graph == "urn:evidence"),
        "{err}"
    );
    assert!(err.to_string().contains("urn:gate"));
    assert!(!has_any_fact(&store, "urn:doc"));
}

mod policy_cache {
    use super::*;

    const RULE: &str = "http://ex/doc-rule";

    fn open(path: &str) -> Store {
        let mut store = Store::open(path).unwrap();
        store.set_base_ns(DEFAULT_BASE_NS);
        store.governance_config_mut().enforce_on_write = true;
        store
    }

    fn typed(store: &Store, subject: &str, class: &str) -> Datum {
        assert_datum(store, subject, RDF_TYPE, type_ref(store, class))
    }

    fn doc(store: &Store) -> Datum {
        typed(store, "http://ex/unlabelled", DOC_TYPE)
    }

    fn denied(store: &mut Store) {
        assert!(matches!(
            store.transact(&[doc(store)], TS, None, None),
            Err(Error::PolicyDenied(_))
        ));
    }

    #[test]
    fn same_write_uses_previous_rules_warm_and_reopened() {
        for reopen in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("policy.db");
            let path = path.to_str().unwrap();
            let mut store = open(path);
            store
                .transact(&[typed(&store, "http://ex/n", NOTE_TYPE)], TS, None, None)
                .unwrap();
            if reopen {
                drop(store);
                store = open(path);
            }
            let mut batch = policy_datums(&store, RULE, DOC_TYPE, REQUIRE_LABEL, "deny");
            batch.push(typed(&store, "http://ex/first", DOC_TYPE));
            store.transact(&batch, TS, None, None).unwrap();
            denied(&mut store);
            drop(store);
            denied(&mut open(path));
        }
    }

    #[test]
    fn refused_addition_and_removal_leave_only_committed_rules() {
        for remove in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("policy.db");
            let path = path.to_str().unwrap();
            let mut store = open(path);
            if remove {
                define_policy(&mut store, RULE, DOC_TYPE, REQUIRE_LABEL);
            }
            define_policy(&mut store, "http://ex/note-rule", NOTE_TYPE, REQUIRE_LABEL);
            let mut batch = policy_datums(&store, RULE, DOC_TYPE, REQUIRE_LABEL, "deny");
            if remove {
                for datum in &mut batch {
                    datum.op = Op::Retract;
                }
            }
            batch.push(typed(&store, "http://ex/blocked", NOTE_TYPE));
            assert!(matches!(
                store.transact(&batch, TS, None, None),
                Err(Error::PolicyDenied(_))
            ));
            let probe = |store: &mut Store| {
                assert_eq!(has_any_fact(store, RULE), remove);
                if remove {
                    denied(store);
                } else {
                    store.transact(&[doc(store)], TS, None, None).unwrap();
                }
            };
            probe(&mut store);
            drop(store);
            probe(&mut open(path));
        }
    }

    #[test]
    fn removing_a_rule_cannot_exempt_the_write_that_removes_it() {
        let mut store = Store::open_in_memory_test_ns().unwrap();
        store.governance_config_mut().enforce_on_write = true;
        define_policy(&mut store, RULE, DOC_TYPE, REQUIRE_LABEL);
        let claim = retract_datum(
            &store,
            RULE,
            &format!("{DEFAULT_BASE_NS}claim"),
            Value::Str(REQUIRE_LABEL.into()),
        );
        assert!(matches!(
            store.transact(&[claim.clone(), doc(&store)], TS, None, None),
            Err(Error::PolicyDenied(_))
        ));
        denied(&mut store);
        store.transact(&[claim], TS, None, None).unwrap();
        store.transact(&[doc(&store)], TS, None, None).unwrap();
    }

    #[test]
    fn window_edits_refresh_even_if_enforcement_is_temporarily_disabled() {
        for enabled in [true, false] {
            let mut store = Store::open_in_memory_test_ns().unwrap();
            store.governance_config_mut().enforce_on_write = true;
            define_policy_with_effect(&mut store, RULE, DOC_TYPE, REQUIRE_LABEL, "escalate");
            let warm = typed(&store, "http://ex/n", NOTE_TYPE);
            store.transact(&[warm], TS, None, None).unwrap();
            store.governance_config_mut().enforce_on_write = enabled;
            let window = assert_datum(
                &store,
                RULE,
                &format!("{DEFAULT_BASE_NS}reversibilityWindowSeconds"),
                Value::Int(90),
            );
            store.transact(&[window], TS, None, None).unwrap();
            store.governance_config_mut().enforce_on_write = true;
            let next = typed(&store, "http://ex/n2", NOTE_TYPE);
            store.transact(&[next], TS, None, None).unwrap();
            let (_, registry) = store.policy_registry.as_ref().unwrap();
            assert_eq!(
                registry.policies_for(DOC_TYPE)[0].reversibility_window,
                Some(90)
            );
        }
    }

    #[test]
    fn warm_writer_observes_another_handles_commit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("policy.db");
        let path = path.to_str().unwrap();
        let mut first = open(path);
        let mut second = open(path);
        first
            .transact(&[typed(&first, "http://ex/n", NOTE_TYPE)], TS, None, None)
            .unwrap();
        define_policy(&mut second, RULE, DOC_TYPE, REQUIRE_LABEL);
        denied(&mut first);
    }

    #[test]
    fn outer_rollback_discards_rules_seen_in_nested_writes() {
        let mut store = Store::open_in_memory_test_ns().unwrap();
        store.governance_config_mut().enforce_on_write = true;
        let batches = [
            (
                0,
                policy_datums(&store, RULE, DOC_TYPE, REQUIRE_LABEL, "deny"),
            ),
            (0, vec![doc(&store)]),
        ];
        assert!(matches!(
            store.transact_graph_batches(&batches, TS, None, None),
            Err(Error::PolicyDenied(_))
        ));
        assert!(!has_any_fact(&store, RULE));
        store.transact(&[doc(&store)], TS, None, None).unwrap();
    }
}
