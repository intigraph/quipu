use super::*;
use proptest::prelude::*;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]
    #[test]
    fn read_grant_preflight_is_read_only_and_revisions_are_monotonic(
        revisions in prop::collection::vec((0u64..64, any::<bool>()), 1..20),
    ) {
        let mut policy = OwnerReadPolicy::open(":memory:", OWNER).unwrap();
        let mut proposed = grant(P, &[A], ReadOperation::Query);
        policy.apply(&proposed, "property fixture").unwrap();
        let mut latest = 1;
        for (revision, revoked) in revisions {
            proposed.revision = revision; proposed.revoked = revoked;
            let before = policy.snapshot().unwrap();
            let checked = policy.preflight_apply(&proposed, "property fixture");
            let after_check = policy.snapshot().unwrap();
            prop_assert_eq!(before.generation, after_check.generation);
            prop_assert_eq!(&before.digest, &after_check.digest);
            prop_assert_eq!(checked.is_ok(), revision > latest);
            let applied = policy.apply(&proposed, "property fixture");
            prop_assert_eq!(applied.is_ok(), revision > latest);
            let after_apply = policy.snapshot().unwrap();
            if revision > latest {
                prop_assert_eq!(after_apply.generation, applied.unwrap());
                prop_assert!(after_apply.generation > before.generation);
                latest = revision;
            } else {
                prop_assert_eq!(after_apply.generation, before.generation);
                prop_assert_eq!(after_apply.digest, before.digest);
            }
        }
    }
}

const P: &str = "urn:principal:p";
const Q: &str = "urn:principal:q";
const OWNER: &str = "urn:principal:owner";
const A: &str = "urn:graph:a";
const B: &str = "urn:graph:b";
const C: &str = "urn:graph:c";

fn identity(principal: &str) -> ReadIdentity {
    let token = format!("fixture-{principal}");
    let registry = serde_json::json!({"version":1,"credentials":[{
        "credential_id":"fixture", "principal":principal, "audience":"quipu",
        "token_sha256": format!("{:x}", Sha256::digest(token.as_bytes()))
    }]});
    let registry = crate::crew_credentials::CredentialRegistry::parse(
        &serde_json::to_vec(&registry).unwrap(),
        "quipu",
    )
    .unwrap();
    ReadIdentity::authenticate_named(&registry, Some(&format!("Bearer {token}"))).unwrap()
}

fn grant(principal: &str, graphs: &[&str], operation: ReadOperation) -> ReadGrant {
    ReadGrant {
        store_wide_shapes: Default::default(),
        version: 1,
        id: format!("urn:grant:{principal}:{operation:?}"),
        principal: principal.into(),
        graphs: graphs.iter().map(|s| (*s).into()).collect(),
        operations: [operation].into(),
        valid_from: 1,
        valid_until: 100,
        max_offline_seconds: 300,
        issuer: OWNER.into(),
        revision: 1,
        revoked: false,
    }
}

fn policy() -> OwnerReadPolicy {
    let mut policy = OwnerReadPolicy::open(":memory:", OWNER).unwrap();
    for operation in [
        ReadOperation::Query,
        ReadOperation::Metadata,
        ReadOperation::Export,
    ] {
        policy
            .apply(&grant(P, &[A, C], operation), "private fixture")
            .unwrap();
        policy
            .apply(&grant(Q, &[B], operation), "private fixture")
            .unwrap();
    }
    policy
}

fn source(hidden: &str) -> Store {
    let mut store = Store::open_in_memory().unwrap();
    // Different hidden terms and registry entries precede the same allowed data.
    let b = store.graph_create(B).unwrap();
    let secret = format!("<urn:hidden:{hidden}> <urn:predicate:hidden> \"{hidden}\" .\n");
    crate::rdf::ingest_assigned_rdf(
        &mut store,
        secret.as_bytes(),
        oxrdfio::RdfFormat::NTriples,
        None,
        "2026-01-01T00:00:00Z",
        None,
        Some(hidden),
        b,
    )
    .unwrap();
    store
        .graph_create(&format!("urn:hidden:graph:{hidden}"))
        .unwrap();
    for (graph, text) in [
        (
            A,
            "<urn:e> <urn:p> <urn:value> .\n<urn:value> <urn:p> <urn:end> .\n",
        ),
        (C, "<urn:context> <urn:p> \"context\" .\n"),
    ] {
        let g = store.graph_create(graph).unwrap();
        crate::rdf::ingest_assigned_rdf(
            &mut store,
            text.as_bytes(),
            oxrdfio::RdfFormat::NTriples,
            None,
            "2026-01-01T00:00:00Z",
            None,
            None,
            g,
        )
        .unwrap();
    }
    store
}

fn view(policy: &OwnerReadPolicy, source: &Store, who: &str, operation: ReadOperation) -> ReadView {
    policy
        .snapshot()
        .unwrap()
        .authorize(&identity(who), operation, None, 2)
        .unwrap()
        .open(source, 2)
        .unwrap()
}

#[test]
fn two_real_stores_have_identical_allowed_query_export_and_metadata() {
    let policy = policy();
    let left = source("one");
    let right = source("different_denied_data");
    for operation in [
        ReadOperation::Query,
        ReadOperation::Export,
        ReadOperation::Metadata,
    ] {
        let a = view(&policy, &left, P, operation);
        let b = view(&policy, &right, P, operation);
        match operation {
            ReadOperation::Query => {
                for model in [false, true] {
                    for query in [
                        "SELECT ?s ?p ?o WHERE { ?s ?p ?o } ORDER BY ?s ?p ?o",
                        "SELECT ?g ?s WHERE { GRAPH ?g { ?s ?p ?o } } ORDER BY ?g ?s",
                        "ASK { <urn:e> <urn:p>+ <urn:end> }",
                        "ASK { <urn:e> <urn:p> ?v FILTER NOT EXISTS { ?v <urn:absent> ?hidden } }",
                        "SELECT ?s WHERE { { SELECT ?s WHERE { ?s <urn:p> ?o } } } ORDER BY ?s",
                        "ASK FROM <urn:graph:a> { <urn:e> <urn:p> <urn:value> }",
                    ] {
                        let first = a.query(query, model, 2).unwrap();
                        let second = b.query(query, model, 2).unwrap();
                        assert_eq!(first, second, "{query}");
                    }
                    let yes = a
                        .query("ASK { <urn:e> <urn:p> <urn:value> }", model, 2)
                        .unwrap();
                    assert!(String::from_utf8(yes).unwrap().contains("true"));
                }
            }
            ReadOperation::Export => {
                assert_eq!(a.export(2).unwrap(), b.export(2).unwrap());
                assert_eq!(a.export(2).unwrap().len(), 2);
            }
            ReadOperation::Metadata => {
                assert_eq!(a.metadata(2).unwrap(), b.metadata(2).unwrap());
                assert_eq!(a.metadata(2).unwrap()[A], 2);
            }
            ReadOperation::Replicate => unreachable!(),
        }
    }
    let q = view(&policy, &left, Q, ReadOperation::Query);
    assert!(
        String::from_utf8(q.query("ASK { ?s ?p ?o }", false, 2).unwrap())
            .unwrap()
            .contains("true")
    );
}

#[test]
fn exact_datasets_and_nested_graph_scopes_refuse_uniformly() {
    let policy = policy();
    let source = source("secret");
    let snapshot = policy.snapshot().unwrap();
    for graphs in [
        vec![B],
        vec![crate::schema::ROOT_GRAPH_IRI],
        vec![A, B],
        vec!["urn:missing"],
        vec![],
    ] {
        let selected = graphs.iter().map(|s| (*s).into()).collect();
        assert_eq!(
            snapshot
                .authorize(&identity(P), ReadOperation::Query, Some(&selected), 2)
                .err()
                .unwrap()
                .to_string(),
            denied().to_string()
        );
    }
    let view = view(&policy, &source, P, ReadOperation::Query);
    for query in [
        "ASK { GRAPH <urn:graph:b> { ?s ?p ?o } }",
        "ASK { GRAPH <urn:missing> { ?s ?p ?o } }",
        "ASK FROM <urn:graph:a> FROM <urn:graph:b> { ?s ?p ?o }",
        "ASK FROM NAMED <urn:graph:b> { GRAPH ?g { ?s ?p ?o } }",
        "ASK { FILTER NOT EXISTS { GRAPH <urn:graph:b> { ?s ?p ?o } } }",
        "SELECT * WHERE { { SELECT * WHERE { GRAPH <urn:graph:b> { ?s ?p ?o } } } }",
        "ASK { SERVICE <https://example.invalid/> { ?s ?p ?o } }",
        "ASK { VALUES ?s {} GRAPH <urn:graph:b> { ?s ?p ?o } }",
    ] {
        assert_eq!(
            view.query(query, false, 2).unwrap_err().to_string(),
            denied().to_string(),
            "{query}"
        );
    }
    assert!(view.export(2).is_err());
    assert!(view.metadata(2).is_err());
}

#[test]
fn revocation_is_atomic_persistent_and_old_views_do_not_revalidate() {
    let file = tempfile::NamedTempFile::new().unwrap();
    let path = file.path().to_str().unwrap();
    let mut policy = OwnerReadPolicy::open(path, OWNER).unwrap();
    let original = grant(P, &[A], ReadOperation::Query);
    let first = policy.apply(&original, "fixture:grant").unwrap();
    let authorized = policy
        .snapshot()
        .unwrap()
        .authorize(&identity(P), ReadOperation::Query, None, 2)
        .unwrap();
    let mut revoked = original.clone();
    revoked.revoked = true;
    revoked.revision = 2;
    let second = policy.apply(&revoked, "fixture:revoke").unwrap();
    assert!(second > first);
    let current = policy.snapshot().unwrap();
    assert!(authorized.recheck(&current, &identity(P), 2).is_err());
    assert!(
        current
            .authorize(&identity(P), ReadOperation::Query, None, 2)
            .is_err()
    );
    assert!(policy.apply(&original, "fixture:stale").is_err());
    drop(policy);
    let reopened = OwnerReadPolicy::open(path, OWNER).unwrap();
    assert!(
        reopened
            .snapshot()
            .unwrap()
            .authorize(&identity(P), ReadOperation::Query, None, 2)
            .is_err()
    );
    assert!(OwnerReadPolicy::open(path, "urn:principal:impostor").is_err());
}

#[test]
fn invalid_identity_no_grant_expiry_and_operation_intersection_deny() {
    let policy = policy();
    let snapshot = policy.snapshot().unwrap();
    assert!(
        snapshot
            .authorize(
                &identity("urn:principal:unbound"),
                ReadOperation::Query,
                None,
                2
            )
            .is_err()
    );
    assert!(
        snapshot
            .authorize(&identity(P), ReadOperation::Replicate, None, 2)
            .is_err()
    );
    assert!(
        snapshot
            .authorize(&identity(P), ReadOperation::Query, None, 100)
            .is_err()
    );
    let registry = crate::crew_credentials::CredentialRegistry::default();
    assert!(ReadIdentity::authenticate_named(&registry, Some("Bearer invalid")).is_err());
    for class in ["legacy_shared_bearer", "caller_declared", "write_only"] {
        let declared = crate::transaction_auth::Identity {
            principal: P.into(),
            credential_id: Some("copied".into()),
            auth_class: class.into(),
            attestation: Default::default(),
        };
        assert!(ReadIdentity::from_verified_request(&declared, 100).is_err());
    }
}

#[test]
fn failed_revision_rolls_back_generation_and_provisional_dictionary_entries() {
    let mut policy = policy();
    let before = policy.snapshot().unwrap();
    policy.store.conn.execute_batch("CREATE TEMP TRIGGER refuse_read_policy BEFORE INSERT ON facts BEGIN SELECT RAISE(ABORT, 'private fixture failure'); END;").unwrap();
    let mut changed = grant(P, &[A], ReadOperation::Query);
    changed.revision = 2;
    changed.revoked = true;
    assert!(policy.apply(&changed, "fixture:failure").is_err());
    let after = policy.snapshot().unwrap();
    assert_eq!(before.generation, after.generation);
    assert_eq!(before.digest, after.digest);
    assert!(
        after
            .authorize(&identity(P), ReadOperation::Query, None, 2)
            .is_ok()
    );
    policy
        .store
        .conn
        .execute_batch("DROP TRIGGER refuse_read_policy")
        .unwrap();
    policy.apply(&changed, "fixture:retry").unwrap();
    assert!(
        policy
            .snapshot()
            .unwrap()
            .authorize(&identity(P), ReadOperation::Query, None, 2)
            .is_err()
    );
}

#[test]
fn malformed_authority_and_policy_missing_are_not_fallbacks() {
    let mut policy = policy();
    let graph = policy.store.committed_graph_id(CONTROL).unwrap().unwrap();
    let invalid = crate::store::Datum {
        entity: policy.store.intern("urn:malformed").unwrap(),
        attribute: policy.store.intern(RECORD).unwrap(),
        value: crate::Value::Str("not JSON".into()),
        valid_from: "2026-01-01T00:00:00Z".into(),
        valid_to: None,
        op: crate::types::Op::Assert,
    };
    policy
        .store
        .transact_to_graph(&[invalid], "2026-01-01T00:00:00Z", None, None, graph)
        .unwrap();
    assert!(policy.snapshot().is_err());
    let dir = tempfile::tempdir().unwrap();
    assert!(
        OwnerReadPolicy::open_existing(dir.path().join("absent").to_str().unwrap(), OWNER).is_err()
    );
    assert!(!dir.path().join("absent").exists());
}

#[test]
fn clock_rollback_and_source_epoch_change_invalidate_owned_views() {
    let policy = policy();
    let source = source("hidden");
    let snapshot = policy.snapshot().unwrap();
    let identity = identity(P);
    let view = snapshot
        .authorize(&identity, ReadOperation::Query, None, 5)
        .unwrap()
        .open(&source, 5)
        .unwrap();
    assert!(view.query("ASK {}", false, 4).is_err());
    assert!(view.recheck(&snapshot, &identity, 4).is_err());
    assert!(view.recheck_source(&source).is_ok());
    source
        .mint_log_epoch("private fixture epoch change")
        .unwrap();
    assert!(view.recheck_source(&source).is_err());
}

#[test]
fn private_scoped_view_cost() {
    let policy = policy();
    let source = source("hidden");
    let rss = || {
        std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|text| {
                text.lines()
                    .find(|line| line.starts_with("VmRSS:"))
                    .map(str::to_owned)
            })
    };
    let before = rss();
    let mut timings = Vec::new();
    let mut payload_bytes = 0;
    for _ in 0..30 {
        let started = std::time::Instant::now();
        let view = view(&policy, &source, P, ReadOperation::Query);
        let result = view
            .query("SELECT ?s WHERE { ?s <urn:p> ?v } ORDER BY ?s", true, 2)
            .unwrap();
        payload_bytes = result.len();
        timings.push(started.elapsed().as_micros());
    }
    timings.sort_unstable();
    eprintln!(
        "PRIVATE_COST calls=30 network_requests=0 p95_us={} response_bytes={} rss_before={before:?} rss_after={:?}; includes policy snapshot+authorization+bounded materialization+query; RSS is this test process, not per-view allocation or production evidence",
        timings[28],
        payload_bytes,
        rss()
    );
}

#[test]
fn concurrent_owner_handles_cannot_commit_the_same_revision_twice() {
    use std::sync::{Arc, Barrier};
    let file = tempfile::NamedTempFile::new().unwrap();
    let path = file.path().to_str().unwrap().to_owned();
    let mut original = OwnerReadPolicy::open(&path, OWNER).unwrap();
    original
        .apply(&grant(P, &[A], ReadOperation::Query), "fixture:first")
        .unwrap();
    let before = original.snapshot().unwrap().generation;
    let barrier = Arc::new(Barrier::new(2));
    let threads: Vec<_> = (0..2)
        .map(|_| {
            let path = path.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                let mut policy = OwnerReadPolicy::open(&path, OWNER).unwrap();
                let mut revision = grant(P, &[A], ReadOperation::Query);
                revision.revision = 2;
                revision.revoked = true;
                barrier.wait();
                policy.apply(&revision, "fixture:concurrent").is_ok()
            })
        })
        .collect();
    let results: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
    assert_eq!(results.into_iter().filter(|success| *success).count(), 1);
    let after = original.snapshot().unwrap();
    assert_eq!(after.generation, before + 1);
    assert!(
        after
            .authorize(&identity(P), ReadOperation::Query, None, 2)
            .is_err()
    );
}

#[test]
fn grants_are_operation_specific_and_invalid_issuer_or_version_has_no_effect() {
    let mut policy = policy();
    let before = policy.snapshot().unwrap().generation;
    let mut invalid = grant(P, &[A], ReadOperation::Query);
    invalid.id = "urn:grant:invalid".into();
    invalid.issuer = "urn:principal:tenant".into();
    assert!(policy.apply(&invalid, "fixture:unqualified").is_err());
    invalid.issuer = OWNER.into();
    invalid.version = 2;
    assert!(policy.apply(&invalid, "fixture:future-version").is_err());
    assert_eq!(policy.snapshot().unwrap().generation, before);
    let mut export = grant(P, &[A], ReadOperation::Export);
    export.revision = 2;
    policy.apply(&export, "fixture:narrow-export").unwrap();
    let c = [C.to_owned()].into();
    assert!(
        policy
            .snapshot()
            .unwrap()
            .authorize(&identity(P), ReadOperation::Query, Some(&c), 2)
            .is_ok()
    );
    assert!(
        policy
            .snapshot()
            .unwrap()
            .authorize(&identity(P), ReadOperation::Export, Some(&c), 2)
            .is_err()
    );
}

#[test]
fn an_oversized_value_refuses_before_materializing_a_partial_view() {
    let policy = policy();
    let mut source = source("hidden");
    let g = source.committed_graph_id(A).unwrap().unwrap();
    let datum = crate::store::Datum {
        entity: source.intern("urn:large").unwrap(),
        attribute: source.intern("urn:p").unwrap(),
        value: crate::Value::Str("x".repeat(16 * 1024 * 1024 + 1)),
        valid_from: "2026-01-01T00:00:00Z".into(),
        valid_to: None,
        op: crate::types::Op::Assert,
    };
    source
        .transact_to_graph(&[datum], "2026-01-01T00:00:00Z", None, None, g)
        .unwrap();
    let authorization = policy
        .snapshot()
        .unwrap()
        .authorize(&identity(P), ReadOperation::Query, None, 2)
        .unwrap();
    assert!(authorization.open(&source, 2).is_err());
}

/// True when a scoped query result exposes the hidden fact stored only in B.
fn exposes_hidden(view: &ReadView) -> bool {
    let bytes = view
        .query(
            "SELECT ?o WHERE { GRAPH ?g { ?s <urn:predicate:hidden> ?o } }",
            false,
            2,
        )
        .unwrap();
    String::from_utf8(bytes).unwrap().contains("secret")
}

/// Each enforcement point has a paired negative. With the point intact the
/// negative holds; with exactly that point disabled the same negative must
/// observe the disclosure. A mutant that changes nothing would mean the
/// negative does not actually test its enforcement point.
#[test]
fn controlled_mutants_each_turn_their_paired_negative_red() {
    use super::mutants::{Mutant, with};
    let policy = policy();
    let source = source("secret");
    let snapshot = policy.snapshot().unwrap();
    let selected_ab: BTreeSet<String> = [A.into(), B.into()].into();
    let p_view = || view(&policy, &source, P, ReadOperation::Query);

    let mut revoked_policy = OwnerReadPolicy::open(":memory:", OWNER).unwrap();
    let original = grant(P, &[A], ReadOperation::Query);
    revoked_policy.apply(&original, "fixture:grant").unwrap();
    let mut revoked = original.clone();
    revoked.revoked = true;
    revoked.revision = 2;
    revoked_policy.apply(&revoked, "fixture:revoke").unwrap();
    let revoked_snapshot = revoked_policy.snapshot().unwrap();

    // (mutant, disclosed?) where `disclosed` is the paired negative's observation.
    let cases: Vec<(Mutant, Box<dyn Fn() -> bool + '_>)> = vec![
        (
            // Q's grant over B must never widen P's default view.
            Mutant::PrincipalMatch,
            Box::new(|| {
                snapshot
                    .authorize(&identity(P), ReadOperation::Query, None, 2)
                    .and_then(|read| read.open(&source, 2))
                    .is_ok_and(|view| exposes_hidden(&view))
            }),
        ),
        (
            // P holds no Replicate grant; query/export grants must not stand in.
            Mutant::OperationMatch,
            Box::new(|| {
                snapshot
                    .authorize(&identity(P), ReadOperation::Replicate, None, 2)
                    .is_ok()
            }),
        ),
        (
            Mutant::RevokedGrant,
            Box::new(|| {
                revoked_snapshot
                    .authorize(&identity(P), ReadOperation::Query, None, 2)
                    .is_ok()
            }),
        ),
        (
            // now=0 is before every fixture grant's valid_from=1.
            Mutant::GrantValidity,
            Box::new(|| {
                snapshot
                    .authorize(&identity(P), ReadOperation::Query, None, 0)
                    .is_ok()
            }),
        ),
        (
            // An explicit {A,B} dataset must refuse in full, never open B.
            Mutant::DatasetSubset,
            Box::new(|| {
                snapshot
                    .authorize(&identity(P), ReadOperation::Query, Some(&selected_ab), 2)
                    .and_then(|read| read.open(&source, 2))
                    .is_ok_and(|view| exposes_hidden(&view))
            }),
        ),
        (
            // An intersection is nonempty for {A,B}, but B remains denied.
            Mutant::DatasetIntersection,
            Box::new(|| {
                snapshot
                    .authorize(&identity(P), ReadOperation::Query, Some(&selected_ab), 2)
                    .and_then(|read| read.open(&source, 2))
                    .is_ok_and(|view| exposes_hidden(&view))
            }),
        ),
        (
            // The scoped copy holds only A and C, so the observable failure is
            // the refusal itself turning into an answer about an ungranted graph.
            Mutant::QueryDatasetClause,
            Box::new(|| {
                p_view()
                    .query("ASK FROM <urn:graph:b> { ?s ?p ?o }", false, 2)
                    .is_ok()
            }),
        ),
        (
            Mutant::QueryGraphScope,
            Box::new(|| {
                p_view()
                    .query("ASK { GRAPH <urn:graph:b> { ?s ?p ?o } }", false, 2)
                    .is_ok()
            }),
        ),
    ];
    for (mutant, disclosed) in &cases {
        assert!(
            !disclosed(),
            "{mutant:?}: negative must hold with enforcement intact"
        );
        assert!(
            with(*mutant, disclosed),
            "{mutant:?}: disabling this enforcement point went undetected"
        );
        assert!(!disclosed(), "{mutant:?}: the switch must clear after use");
    }
}

/// aegis-44r G3: two real stores that differ ONLY in denied material, across
/// more surfaces than one hidden fact: the denied graph's label, store-wide
/// shape names, and the NUMBER of earlier writes (so transaction ids, term ids
/// and per-store counts of the allowed data differ). Every surface a scoped
/// view exposes (query bytes and media type, export, metadata) and every
/// refusal body must be identical. Search is not a surface of `ReadView`.
fn rich(hidden: &str, extra_writes: usize) -> Store {
    let mut store = Store::open_in_memory().unwrap();
    let b = store.graph_create(B).unwrap();
    for n in 0..=extra_writes {
        let text = format!("<urn:hidden:{hidden}:{n}> <urn:predicate:hidden> \"{hidden} {n}\" .\n");
        crate::rdf::ingest_assigned_rdf(
            &mut store,
            text.as_bytes(),
            oxrdfio::RdfFormat::NTriples,
            None,
            "2026-01-01T00:00:00Z",
            Some(&format!("actor-{hidden}")),
            Some(&format!("source-{hidden}-{n}")),
            b,
        )
        .unwrap();
    }
    let kind = if extra_writes == 0 {
        "operational"
    } else {
        "archive"
    };
    let label = crate::store::labels::GraphLabel {
        kind: Some(crate::lattice_kind::DataKind::parse(kind).unwrap()),
        ..Default::default()
    };
    store
        .set_graph_label(B, &label, "2026-01-01T00:00:00Z", Some(hidden))
        .unwrap();
    store
        .graph_create(&format!("urn:hidden:graph:{hidden}"))
        .unwrap();
    #[cfg(feature = "shacl")]
    store
        .load_shapes(
            &format!("hidden-shapes-{hidden}"),
            "@prefix sh: <http://www.w3.org/ns/shacl#> .\n<urn:shape:x> a sh:NodeShape .\n",
            "2026-01-01T00:00:00Z",
        )
        .unwrap();
    for (graph, text) in [
        (
            A,
            "<urn:e> <urn:p> <urn:value> .\n<urn:value> <urn:p> <urn:end> .\n",
        ),
        (C, "<urn:context> <urn:p> \"context\" .\n"),
    ] {
        let g = store.graph_create(graph).unwrap();
        crate::rdf::ingest_assigned_rdf(
            &mut store,
            text.as_bytes(),
            oxrdfio::RdfFormat::NTriples,
            None,
            "2026-01-01T00:00:00Z",
            None,
            None,
            g,
        )
        .unwrap();
    }
    store
}

#[test]
fn denied_labels_shapes_and_write_history_change_no_public_output() {
    let policy = policy();
    let left = rich("one", 0);
    let right = rich("two", 5);
    let (a, b) = (
        view(&policy, &left, P, ReadOperation::Query),
        view(&policy, &right, P, ReadOperation::Query),
    );
    for model in [false, true] {
        for query in [
            "SELECT ?s ?p ?o WHERE { ?s ?p ?o } ORDER BY ?s ?p ?o",
            "SELECT (COUNT(*) AS ?n) WHERE { ?s ?p ?o }",
            "SELECT ?g (COUNT(*) AS ?n) WHERE { GRAPH ?g { ?s ?p ?o } } GROUP BY ?g ORDER BY ?g",
            "SELECT DISTINCT ?p WHERE { ?s ?p ?o } ORDER BY ?p",
            "SELECT (STR(?o) AS ?v) WHERE { ?s ?p ?o FILTER(isLiteral(?o)) } ORDER BY ?v",
            "ASK { ?s <urn:predicate:hidden> ?o }",
        ] {
            let first = a.query_response(query, model, 2).unwrap();
            let second = b.query_response(query, model, 2).unwrap();
            assert_eq!(first, second, "model={model} {query}");
        }
    }
    let hidden_absent = a
        .query("ASK { ?s <urn:predicate:hidden> ?o }", false, 2)
        .unwrap();
    assert!(String::from_utf8(hidden_absent).unwrap().contains("false"));
    // Refusal bodies: a denied graph, a graph that exists only in the LEFT
    // store, one only in the RIGHT store, and one in neither all read the same.
    for graph in [
        B,
        "urn:hidden:graph:one",
        "urn:hidden:graph:two",
        "urn:missing",
    ] {
        for query in [
            format!("ASK {{ GRAPH <{graph}> {{ ?s ?p ?o }} }}"),
            format!("ASK FROM <{graph}> {{ ?s ?p ?o }}"),
        ] {
            let first = a.query(&query, false, 2).unwrap_err().to_string();
            let second = b.query(&query, false, 2).unwrap_err().to_string();
            assert_eq!(first, second, "{query}");
            assert_eq!(first, denied().to_string(), "{query}");
        }
        let selected = [graph.to_owned()].into_iter().collect();
        for store in [&left, &right] {
            let err = policy
                .snapshot()
                .unwrap()
                .authorize(&identity(P), ReadOperation::Query, Some(&selected), 2)
                .err()
                .unwrap()
                .to_string();
            assert_eq!(err, denied().to_string(), "{graph}");
            let _ = store;
        }
    }
    let (ea, eb) = (
        view(&policy, &left, P, ReadOperation::Export),
        view(&policy, &right, P, ReadOperation::Export),
    );
    assert_eq!(ea.export(2).unwrap(), eb.export(2).unwrap());
    let (ma, mb) = (
        view(&policy, &left, P, ReadOperation::Metadata),
        view(&policy, &right, P, ReadOperation::Metadata),
    );
    assert_eq!(ma.metadata(2).unwrap(), mb.metadata(2).unwrap());
}

fn store_revision(policy: &mut OwnerReadPolicy, key: &ReadGrant, json: String) {
    let store = &mut policy.store;
    let graph = store.committed_graph_id(CONTROL).unwrap().unwrap();
    let record = crate::store::Datum {
        entity: store.intern(&revision_iri(key)).unwrap(),
        attribute: store.intern(RECORD).unwrap(),
        value: crate::Value::Str(json),
        valid_from: crate::time::now_iso(),
        valid_to: None,
        op: crate::types::Op::Assert,
    };
    let typed = crate::store::Datum {
        attribute: store.intern(crate::namespace::RDF_TYPE).unwrap(),
        value: crate::Value::Ref(store.intern(REVISION).unwrap()),
        ..record.clone()
    };
    store
        .transact_to_graph(&[record, typed], &crate::time::now_iso(), None, None, graph)
        .unwrap();
}

#[test]
fn unreadable_read_revision_blocks_its_subject_across_all_revisions() {
    use ReadOperation::{Export, Metadata, Query};
    for bad_revision in [1, 2] {
        let mut policy = OwnerReadPolicy::open(":memory:", OWNER).unwrap();
        for operation in [Query, Metadata, Export] {
            policy.apply(&grant(Q, &[B], operation), "fixture").unwrap();
        }
        let mut target = grant(P, &[A], Query);
        if bad_revision == 2 {
            policy.apply(&target, "fixture").unwrap();
            let before = policy.snapshot().unwrap();
            assert!(before.authorize(&identity(P), Query, None, 2).is_ok());
            assert!(before.authorize(&identity(P), Export, None, 2).is_err());
        }

        target.revision = bad_revision;
        let mut future = serde_json::to_value(&target).unwrap();
        future["future"] = true.into();
        future["revoked"] = true.into();
        assert!(serde_json::from_value::<ReadGrant>(future.clone()).is_err());
        store_revision(&mut policy, &target, future.to_string());
        if bad_revision == 1 {
            target.revision = 2;
            store_revision(
                &mut policy,
                &target,
                serde_json::to_string(&target).unwrap(),
            );
        }
        let after = policy.snapshot().unwrap();
        assert_eq!(after.blocked.len(), 1);
        assert!(after.authorize(&identity(P), Query, None, 2).is_err());
        for operation in [Query, Metadata, Export] {
            assert!(after.authorize(&identity(Q), operation, None, 2).is_ok());
        }
        target.revision = 3;
        assert!(policy.apply(&target, "fixture").is_err());
    }
}

#[test]
fn untrusted_read_issuer_or_binding_refuses_the_entire_policy() {
    let mut key = grant(P, &[A], ReadOperation::Query);
    key.revision = 2;
    let mut other_id = grant(Q, &[B], ReadOperation::Query);
    other_id.revision = 2;
    let mut other_revision = key.clone();
    other_revision.revision = 3;
    let mut other_issuer = key.clone();
    other_issuer.issuer = "urn:principal:impostor".into();
    for payload in [other_id, other_revision, other_issuer] {
        // A second defect must not downgrade the refusal to one blocked ID.
        for max_offline_seconds in [300, 600] {
            let mut payload = payload.clone();
            payload.max_offline_seconds = max_offline_seconds;
            let mut policy = policy();
            store_revision(&mut policy, &key, serde_json::to_string(&payload).unwrap());
            assert!(policy.snapshot().is_err());
        }
    }
}

#[test]
fn unusable_read_record_blocks_only_its_own_id() {
    use ReadOperation::{Export, Metadata, Query};
    let mut key = grant(P, &[A], Query);
    key.revision = 2;
    let mut offline = key.clone();
    offline.max_offline_seconds = 600;
    let mut version = key.clone();
    version.version = 0;
    let mut empty = key.clone();
    empty.graphs.clear();
    for json in [
        "{".to_owned(),
        serde_json::to_string(&offline).unwrap(),
        serde_json::to_string(&version).unwrap(),
        serde_json::to_string(&empty).unwrap(),
    ] {
        let mut policy = policy();
        let before = policy.snapshot().unwrap();
        assert!(before.authorize(&identity(P), Query, None, 2).is_ok());
        store_revision(&mut policy, &key, json);
        let mut newer = key.clone();
        for revision in [None, Some(3)] {
            // First the older valid revision 1, then also a newer valid one.
            if let Some(revision) = revision {
                newer.revision = revision;
                store_revision(&mut policy, &newer, serde_json::to_string(&newer).unwrap());
            }
            let after = policy.snapshot().unwrap();
            assert_eq!(after.blocked, [grant_key(&key.id)].into());
            assert!(after.authorize(&identity(P), Query, None, 2).is_err());
            for operation in [Metadata, Export] {
                assert!(after.authorize(&identity(P), operation, None, 2).is_ok());
            }
            for operation in [Query, Metadata, Export] {
                assert!(after.authorize(&identity(Q), operation, None, 2).is_ok());
            }
        }
        newer.revision = 4;
        assert!(policy.apply(&newer, "fixture").is_err());
    }
}

#[test]
fn invalid_record_still_proves_the_policy_owner() {
    let file = tempfile::NamedTempFile::new().unwrap();
    let path = file.path().to_str().unwrap();
    let mut invalid = grant(P, &[A], ReadOperation::Query);
    invalid.max_offline_seconds = 600;
    let mut policy = OwnerReadPolicy::open(path, OWNER).unwrap();
    store_revision(
        &mut policy,
        &invalid,
        serde_json::to_string(&invalid).unwrap(),
    );
    drop(policy);
    assert!(OwnerReadPolicy::open(path, "urn:principal:impostor").is_err());
    let mut policy = OwnerReadPolicy::open(path, OWNER).unwrap();
    policy
        .apply(&grant(Q, &[B], ReadOperation::Query), "fixture")
        .unwrap();
    let snapshot = policy.snapshot().unwrap();
    for (who, allowed) in [(P, false), (Q, true)] {
        let read = snapshot.authorize(&identity(who), ReadOperation::Query, None, 2);
        assert_eq!(read.is_ok(), allowed);
    }
}

#[test]
fn refused_owner_open_preserves_all_policy_facts() {
    let impostor = "urn:principal:impostor";
    for (readable, unreadable) in [(true, false), (true, true), (false, true)] {
        let file = tempfile::NamedTempFile::new().unwrap();
        let path = file.path().to_str().unwrap();
        let mut policy = OwnerReadPolicy::open(path, OWNER).unwrap();
        let mut key = grant(P, &[A], ReadOperation::Query);
        if unreadable {
            store_revision(&mut policy, &key, "{".into());
            key.revision += 1;
        }
        if readable {
            store_revision(&mut policy, &key, serde_json::to_string(&key).unwrap());
        }
        drop(policy);

        let state = || {
            let store = Store::open_read_only(path).unwrap();
            let graph = store.committed_graph_id(CONTROL).unwrap().unwrap();
            (
                store.latest_tx_id().unwrap(),
                store.current_facts_in_graph(graph).unwrap(),
            )
        };
        let before = state();
        assert!(OwnerReadPolicy::open(path, impostor).is_err());
        assert!(OwnerReadPolicy::open_existing(path, impostor).is_err());
        assert_eq!(state(), before);
        assert_eq!(
            OwnerReadPolicy::open_existing(path, OWNER).is_ok(),
            readable
        );
    }
}

#[test]
fn each_blocked_read_id_is_logged_once_by_hash_without_contents() {
    use crate::metrics::refusals::BLOCKED_LOG;
    let mut policy = policy();
    let mut keys = Vec::new();
    for name in ["first", "second"] {
        let mut bad = grant(&format!("urn:logged:{name}"), &[A], ReadOperation::Query);
        bad.max_offline_seconds = 600;
        store_revision(&mut policy, &bad, serde_json::to_string(&bad).unwrap());
        for _ in 0..3 {
            policy.snapshot().unwrap();
        }
        keys.push(grant_key(&bad.id));
        let expected: Vec<_> = keys
            .iter()
            .map(|key| format!("blocked stored read grant ID {key:?}"))
            .collect();
        BLOCKED_LOG.with(|log| assert_eq!(*log.borrow(), expected));
    }
}

/// Replace the stored record of `key` with a raw `SQLite` expression.
fn store_raw(policy: &OwnerReadPolicy, key: &ReadGrant, sql: &str) -> rusqlite::Result<usize> {
    let store = &policy.store;
    let entity = store.intern(&revision_iri(key)).unwrap();
    let record = store.intern(RECORD).unwrap();
    store.conn.execute(
        &format!("UPDATE facts SET v={sql} WHERE e=?1 AND a=?2"),
        [entity, record],
    )
}

fn hex_literal(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut sql = String::from("x'");
    for byte in bytes {
        let _ = write!(sql, "{byte:02x}");
    }
    sql + "'"
}

/// One row per kind of unusable content: name and the raw stored expression.
fn unusable_read_records(good: &ReadGrant) -> Vec<(&'static str, String)> {
    use crate::Value;
    let json = serde_json::to_value(good).unwrap();
    let text = json.to_string();
    let encoded = |value: Value| hex_literal(&value.to_bytes());
    let string = |text: &str| encoded(Value::Str(text.into()));
    let with = |field: &str, value: serde_json::Value| {
        let mut json = json.clone();
        json[field] = value;
        string(&json.to_string())
    };
    let positional = serde_json::json!([
        good.version,
        good.id,
        good.principal,
        good.graphs,
        good.store_wide_shapes,
        good.operations,
        good.valid_from,
        good.valid_until,
        good.max_offline_seconds,
        good.issuer,
        good.revision,
        good.revoked
    ]);
    let typed = |datatype: &str| {
        encoded(Value::Typed {
            lexical: text.clone(),
            datatype: datatype.into(),
        })
    };
    vec![
        // Raw column values that are not an encoded RDF term.
        ("blob", "x'ff00'".into()),
        ("empty blob", "x''".into()),
        ("text", format!("'{text}'")),
        ("invalid UTF-8 text", "CAST(x'ff00' AS TEXT)".into()),
        ("empty raw text", "''".into()),
        ("integer", "7".into()),
        ("real", "1.5".into()),
        // Encoded RDF terms other than a plain string.
        ("invalid UTF-8 string", "x'01ff00'".into()),
        ("bytes", encoded(Value::Bytes(text.clone().into_bytes()))),
        ("integer term", encoded(Value::Int(7))),
        ("real term", encoded(Value::Float(1.5))),
        ("boolean term", encoded(Value::Bool(true))),
        ("reference", encoded(Value::Ref(1))),
        ("truncated typed term", "x'07ff'".into()),
        (
            "rdf:JSON",
            typed("http://www.w3.org/1999/02/22-rdf-syntax-ns#JSON"),
        ),
        ("other datatype", typed("urn:test:datatype")),
        (
            "language-tagged",
            encoded(Value::Lang {
                lexical: text.clone(),
                lang: "en".into(),
            }),
        ),
        // Plain strings without a usable grant.
        ("empty string", string("")),
        ("JSON list", string("[]")),
        ("JSON positional list", string(&positional.to_string())),
        ("JSON number", string("7")),
        ("JSON null", string("null")),
        ("cut-off JSON", string(&text[..text.len() / 2])),
        ("deeply nested JSON", string(&"[".repeat(100_000))),
        ("unknown field", with("future", true.into())),
        ("failed validation", with("max_offline_seconds", 600.into())),
        ("very long text", string(&"x".repeat(4 << 20))),
        (
            "very long principal",
            with("principal", format!("urn:{}", "x".repeat(4 << 20)).into()),
        ),
    ]
}

#[test]
fn every_unusable_read_content_blocks_exactly_its_own_id() {
    use crate::metrics::refusals::BLOCKED_LOG;
    let query = ReadOperation::Query;
    let mut good = grant(P, &[A], query);
    good.revision = 2;
    let mut failures = Vec::new();
    for (index, (name, _)) in unusable_read_records(&good).iter().enumerate() {
        let mut key = good.clone();
        key.id = format!("urn:table:read:{index}");
        let sql = &unusable_read_records(&key)[index].1;
        let mut policy = OwnerReadPolicy::open(":memory:", OWNER).unwrap();
        policy.apply(&grant(Q, &[B], query), "fixture").unwrap();
        let mut older = key.clone();
        older.revision = 1;
        policy.apply(&older, "fixture").unwrap();
        let allowed = |policy: &OwnerReadPolicy, who| {
            policy
                .snapshot()
                .is_ok_and(|s| s.authorize(&identity(who), query, None, 2).is_ok())
        };
        // Valid control: the same revision authorizes until its content breaks.
        policy.apply(&key, "fixture").unwrap();
        assert!(allowed(&policy, P) && allowed(&policy, Q), "{name}");
        BLOCKED_LOG.with(|log| log.borrow_mut().clear());

        assert_eq!(store_raw(&policy, &key, sql).unwrap(), 1, "{name}");
        // Newest revision unusable over a valid older one.
        let mut result = vec![!allowed(&policy, P), allowed(&policy, Q)];
        // Older revision unusable under a valid newer one.
        let mut newer = key.clone();
        newer.revision = 3;
        store_revision(&mut policy, &newer, serde_json::to_string(&newer).unwrap());
        result.extend([!allowed(&policy, P), allowed(&policy, Q)]);
        newer.revision = 4;
        result.push(policy.apply(&newer, "fixture").is_err());
        let expected = format!("blocked stored read grant ID {:?}", grant_key(&key.id));
        result.push(BLOCKED_LOG.with(|log| *log.borrow() == [expected]));
        if result.contains(&false) {
            failures.push((*name, result));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");

    // The column is NOT NULL, so a NULL record cannot be stored.
    let policy = policy();
    let error = store_raw(&policy, &grant(P, &[A, C], query), "NULL").unwrap_err();
    assert!(error.to_string().contains("NOT NULL"), "{error}");
}

#[test]
fn unusable_read_content_never_hides_an_untrusted_key() {
    let key = grant(P, &[A, C], ReadOperation::Query);
    let subject = revision_iri(&key);
    for sql in ["x'ff00'", "x'017b'"] {
        for change in [
            // No ID or revision outside the content.
            format!("UPDATE terms SET iri='urn:other' WHERE iri='{subject}'"),
            format!("UPDATE terms SET iri='{subject}x' WHERE iri='{subject}'"),
            // A record without its type, and one under another predicate.
            format!(
                "DELETE FROM facts WHERE e=(SELECT id FROM terms WHERE iri='{subject}')
                 AND a!=(SELECT id FROM terms WHERE iri='{RECORD}')"
            ),
            format!("UPDATE terms SET iri='urn:other' WHERE iri='{RECORD}'"),
        ] {
            let policy = policy();
            assert_eq!(store_raw(&policy, &key, sql).unwrap(), 1);
            assert_eq!(policy.snapshot().unwrap().blocked.len(), 1);
            assert_eq!(policy.store.conn.execute(&change, []).unwrap(), 1);
            policy.store.term_cache.borrow_mut().clear_persistent();
            assert!(policy.snapshot().is_err(), "{change}");
        }
    }
}
