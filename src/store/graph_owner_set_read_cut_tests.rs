//! Phase 3 S3 (aegis-n0wc.5): the composed reader's publication cut. A
//! participant batch across two set files is visible to a composed read in
//! ALL its files or NONE: an applied but unpublished participant reads at its
//! pre-batch head (the old cut) until the home journal says PUBLISHED.
//! Fixture: a legacy file plus two routed set files, each in its own term
//! space, read black-box through the authorized composed ATTACH view.
use super::*;
use crate::store::{
    Datum,
    graph_owner::participant::{
        CrashPoint, Member, ParticipantBatch, Recovery, commit, recover, with_crash,
    },
};
use crate::transaction_auth::{AttestationSlot, Identity, with_identity};
use crate::types::{Op, Value as TermValue};

const A_DATA: &str = "urn:alpha:data";
const B_DATA: &str = "urn:beta:data";
const SETS: [(&str, &str, i64); 2] = [("alpha", A_DATA, 3), ("beta", B_DATA, 4)];

struct Cut {
    root: std::path::PathBuf,
    _dir: Option<tempfile::TempDir>,
    dataset: GraphSetDataset,
    admission: ComposedReadAdmission,
    /// Per set file: (urn:item, urn:value) term ids in that file's space.
    terms: Vec<(i64, i64)>,
}

/// Create the three files once: alpha and beta each hold `urn:item
/// urn:value "old"`, then are respaced into disjoint term spaces.
fn create(root: &Path) {
    let mut legacy = file(root, "legacy", &[REFS]);
    write(&mut legacy, REFS, "<urn:ref> <urn:p> <urn:o> .");
    for i in 0..96 {
        legacy.intern(&format!("urn:legacy-pad:{i}")).unwrap();
    }
    drop(legacy);
    for (name, graph, space) in SETS {
        let scratch = tempfile::tempdir().unwrap();
        let mut store = file(scratch.path(), name, &[graph]);
        write(&mut store, graph, "<urn:item> <urn:value> \"old\" .");
        let path = root.join(format!("{name}.db"));
        let source = scratch.path().join(format!("{name}.db"));
        drop(store);
        crate::store::respace::respace_file(&source, &path, space).unwrap();
    }
}

/// (Re)open the dataset from existing files, as a restarted server would.
fn open_cut(root: &Path, dir: Option<tempfile::TempDir>) -> Cut {
    let legacy = Store::open(root.join("legacy.db").to_str().unwrap()).unwrap();
    let mut stores = Vec::new();
    let mut terms = Vec::new();
    for (name, _, _) in SETS {
        let store = Store::open(root.join(format!("{name}.db")).to_str().unwrap()).unwrap();
        terms.push((
            store.lookup("urn:item").unwrap().unwrap(),
            store.lookup("urn:value").unwrap().unwrap(),
        ));
        stores.push(store);
    }
    let catalog = Arc::new(
        GraphSetCatalog::new(
            7,
            &legacy.store_id().unwrap(),
            stores
                .iter()
                .zip(SETS)
                .map(|(store, (name, graph, _))| GraphSet {
                    owner: pin(store, name, graph),
                    graphs: vec![graph.into()],
                })
                .collect(),
            Budget {
                max_owners: 2,
                queued_per_owner: 1,
                readers_per_owner: 1,
                max_queued: 2,
                max_connections: 6,
            },
            4,
        )
        .unwrap()
        .with_legacy_graphs(
            pin(&legacy, "legacy", ROOT_GRAPH_IRI),
            vec![ROOT_GRAPH_IRI.into(), REFS.into()],
        )
        .unwrap(),
    );
    let admission =
        ComposedReadAdmission::for_graph_sets(catalog.clone(), 768, 3, 1, reservation()).unwrap();
    let owners = stores
        .into_iter()
        .zip(SETS)
        .map(|(store, (_, graph, _))| {
            GraphSetOwner::prepare(
                catalog.clone(),
                root,
                graph,
                store,
                "policy-v1",
                admission.allocation(),
            )
            .unwrap()
        })
        .collect();
    let dataset = GraphSetDataset::prepare(
        catalog,
        root,
        legacy,
        owners,
        "policy-v1",
        admission.allocation(),
    )
    .unwrap();
    Cut {
        root: root.to_path_buf(),
        _dir: dir,
        dataset,
        admission,
        terms,
    }
}

fn fixture() -> Cut {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    create(&root);
    open_cut(&root, Some(dir))
}

/// Simulated restart: drop every owner and reopen from the same files.
fn restart(cut: Cut) -> Cut {
    let Cut {
        root,
        _dir,
        dataset,
        admission,
        ..
    } = cut;
    // Release every lease before reopening the files.
    drop(dataset);
    drop(admission);
    open_cut(&root, _dir)
}

fn owner<'a>(cut: &'a Cut, graph: &str) -> &'a GraphSetOwner {
    &cut.dataset.routed[graph]
}

/// One batch: in each file assert `urn:item urn:value "new"` and retract "old".
fn batch<'a>(cut: &'a Cut, id: &str) -> ParticipantBatch<'a> {
    let members = SETS
        .iter()
        .enumerate()
        .map(|(index, (_, graph, _))| {
            let owner = owner(cut, graph);
            let route = owner.owner.catalog_route();
            let (entity, attribute) = cut.terms[index];
            let datum = |value: &str, op| Datum {
                entity,
                attribute,
                value: TermValue::Str(value.into()),
                valid_from: "2026-01-01T00:00:00Z".into(),
                valid_to: None,
                op,
            };
            Member {
                owner,
                requests: vec![crate::graph_catalog::WriteRequest {
                    graph: Some(graph),
                    catalog_revision: 7,
                    owner_generation: Some(3),
                    policy: "policy-v1",
                    signed: false,
                    cross_graph_context: false,
                }],
                batch: GraphSetBatch {
                    store_id: route.store_id.clone(),
                    log_epoch: route.log_epoch.clone(),
                    graphs: vec![(
                        (*graph).into(),
                        vec![datum("new", Op::Assert), datum("old", Op::Retract)],
                    )],
                    timestamp: "2026-01-01T00:00:00Z".into(),
                    actor: Some("fixture".into()),
                    source: Some("fixture".into()),
                },
            }
        })
        .collect();
    ParticipantBatch {
        batch_id: id.into(),
        members,
    }
}

fn as_writer<T>(work: impl FnOnce() -> T) -> T {
    with_identity(
        Some(Identity {
            principal: "urn:principal:writer".into(),
            credential_id: None,
            auth_class: "test".into(),
            attestation: AttestationSlot::default(),
        }),
        work,
    )
}

/// Run one composed SPARQL query over exactly `graphs`.
fn query(cut: &Cut, graphs: &[&str], body: &str) -> Result<serde_json::Value> {
    let (policy, identity) = authority(graphs);
    let policy = policy.snapshot().unwrap();
    let permit = cut.admission.try_reserve()?;
    let from: String = graphs
        .iter()
        .map(|g| format!("FROM NAMED <{g}> "))
        .collect();
    let output = cut
        .dataset
        .read_attached(graphs, deadline(), |reads, checkout| {
            let view = policy
                .authorize(&identity, ReadOperation::Query, None, 2)?
                .open_attached_cut(reads, checkout, permit, 2, deadline())?;
            view.query(&body.replace("{from}", &from), false, 2)
        })?;
    Ok(serde_json::from_slice(&output).unwrap())
}

/// Facts about urn:item visible to an aggregate (a different evaluator path).
fn counted(cut: &Cut, graphs: &[&str]) -> i64 {
    let json = query(
        cut,
        graphs,
        "SELECT (COUNT(*) AS ?n) {from} WHERE { GRAPH ?g { <urn:item> ?p ?o } }",
    )
    .unwrap();
    json["results"]["bindings"][0]["n"]["value"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap()
}

/// The composed answer: sorted (graph, value) pairs for urn:item urn:value.
fn seen(cut: &Cut, graphs: &[&str]) -> Result<Vec<(String, String)>> {
    let (policy, identity) = authority(graphs);
    let policy = policy.snapshot().unwrap();
    let permit = cut.admission.try_reserve()?;
    let output = cut
        .dataset
        .read_attached(graphs, deadline(), |reads, checkout| {
            let view = policy
                .authorize(&identity, ReadOperation::Query, None, 2)?
                .open_attached_cut(reads, checkout, permit, 2, deadline())?;
            let from: String = graphs
                .iter()
                .map(|g| format!("FROM NAMED <{g}> "))
                .collect();
            view.query(
                &format!(
                    "SELECT ?g ?v {from} WHERE {{ GRAPH ?g {{ <urn:item> <urn:value> ?v }} }}"
                ),
                false,
                2,
            )
        })?;
    let json: serde_json::Value = serde_json::from_slice(&output).unwrap();
    let mut rows: Vec<_> = json["results"]["bindings"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|row| {
            (
                row["g"]["value"].as_str().unwrap().to_owned(),
                row["v"]["value"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    rows.sort();
    Ok(rows)
}

fn both(value: &str) -> Vec<(String, String)> {
    vec![(A_DATA.into(), value.into()), (B_DATA.into(), value.into())]
}

fn crashed_at(point: CrashPoint) -> Cut {
    let cut = fixture();
    assert_eq!(seen(&cut, &[A_DATA, B_DATA]).unwrap(), both("old"));
    let error = as_writer(|| with_crash(point, || commit(&batch(&cut, "batch-cut")))).unwrap_err();
    assert!(
        error.to_string().contains("injected participant crash"),
        "{error}"
    );
    restart(cut)
}

#[test]
fn an_unpublished_apply_in_one_file_reads_as_the_old_cut_in_both() {
    // "A crash between participants publishes neither": alpha applied, beta not.
    let cut = crashed_at(CrashPoint::AfterApply(0));
    assert_eq!(seen(&cut, &[A_DATA, B_DATA]).unwrap(), both("old"));
    // Recovery publishes the complete new cut, exactly once.
    let (alpha, beta) = (owner(&cut, A_DATA), owner(&cut, B_DATA));
    assert!(matches!(
        recover(&[alpha, beta], "batch-cut").unwrap(),
        Recovery::Published(_)
    ));
    assert_eq!(seen(&cut, &[A_DATA, B_DATA]).unwrap(), both("new"));
}

#[test]
fn every_file_applied_but_unpublished_still_reads_as_the_old_cut() {
    let cut = crashed_at(CrashPoint::AfterApply(1));
    // The retraction of "old" is installed in both files, yet masked.
    assert_eq!(seen(&cut, &[A_DATA, B_DATA]).unwrap(), both("old"));
    // An aggregate sees the same old cut: one fact per file, not 0 or 2.
    assert_eq!(counted(&cut, &[A_DATA, B_DATA]), 2);
    let (alpha, beta) = (owner(&cut, A_DATA), owner(&cut, B_DATA));
    recover(&[alpha, beta], "batch-cut").unwrap();
    assert_eq!(counted(&cut, &[A_DATA, B_DATA]), 2);
    assert_eq!(seen(&cut, &[A_DATA, B_DATA]).unwrap(), both("new"));
}

#[test]
fn a_published_home_decision_reads_as_the_new_cut_before_fences_release() {
    let cut = crashed_at(CrashPoint::AfterPublish);
    assert_eq!(seen(&cut, &[A_DATA, B_DATA]).unwrap(), both("new"));
}

#[test]
fn a_single_unhomed_participant_reads_its_cut_from_the_home_journal_or_refuses() {
    // beta selected alone; its batch home is alpha (first in canonical order).
    let cut = crashed_at(CrashPoint::AfterApply(1));
    assert_eq!(
        seen(&cut, &[B_DATA]).unwrap(),
        vec![(B_DATA.into(), "old".into())]
    );
    let published = crashed_at(CrashPoint::AfterPublish);
    assert_eq!(
        seen(&published, &[B_DATA]).unwrap(),
        vec![(B_DATA.into(), "new".into())]
    );
    // With the home file gone the old cut is not provable: refuse. (The
    // dataset keeps alpha's owner, but alpha is not selected, so only the
    // home lookup can notice.)
    std::fs::rename(cut.root.join("alpha.db"), cut.root.join("alpha.moved")).unwrap();
    let error = seen(&cut, &[B_DATA]).unwrap_err();
    assert!(error.to_string().contains("home"), "{error}");
}

#[test]
fn a_live_participant_writer_refuses_the_composed_read_never_a_partial_cut() {
    let cut = fixture();
    let held = owner(&cut, B_DATA).owner.writer.lock();
    let error = seen(&cut, &[A_DATA, B_DATA]).unwrap_err();
    drop(held);
    assert!(error.to_string().contains("fence occupied"), "{error}");
    assert_eq!(seen(&cut, &[A_DATA, B_DATA]).unwrap(), both("old"));
}

#[test]
fn single_file_owner_reads_keep_refusing_an_unpublished_file() {
    let cut = crashed_at(CrashPoint::AfterApply(0));
    let error = owner(&cut, A_DATA)
        .owner
        .read(Store::latest_tx_id)
        .unwrap_err();
    assert!(error.to_string().contains("unpublished"), "{error}");
}

#[test]
fn an_unselected_home_without_a_decision_or_with_another_identity_refuses() {
    // beta selected alone, its batch applied in both files but unpublished;
    // the home (alpha) is read from its file. Each damage makes the old cut
    // unprovable, so the composed read refuses instead of guessing a cut.
    let cases = [
        ("DELETE FROM participant_journal", "no decision"),
        ("DROP TABLE participant_journal", "no decision"),
        (
            "UPDATE store_identity SET store_id = 'urn:uuid:foreign-store' WHERE id = 1",
            "identity differs",
        ),
        (
            "UPDATE log_epoch SET epoch = 'urn:uuid:foreign-epoch' WHERE id = 1",
            "identity differs",
        ),
    ];
    for (damage, expected) in cases {
        let cut = crashed_at(CrashPoint::AfterApply(1));
        assert_eq!(
            seen(&cut, &[B_DATA]).unwrap(),
            vec![(B_DATA.into(), "old".into())],
            "control before: {damage}"
        );
        rusqlite::Connection::open(cut.root.join("alpha.db"))
            .unwrap()
            .execute_batch(damage)
            .unwrap();
        let error = seen(&cut, &[B_DATA]).unwrap_err();
        assert!(error.to_string().contains(expected), "{damage}: {error}");
    }
}

#[test]
fn an_unselected_home_file_id_that_is_not_a_plain_name_refuses() {
    // The recorded home file id becomes a path. Anything that could leave the
    // participants' directory refuses before any file is opened.
    for bad in ["../alpha", "sub/alpha", "..", ""] {
        let cut = crashed_at(CrashPoint::AfterApply(1));
        rusqlite::Connection::open(cut.root.join("beta.db"))
            .unwrap()
            .execute("UPDATE participant_intents SET home_file_id = ?1", [bad])
            .unwrap();
        let error = seen(&cut, &[B_DATA]).unwrap_err();
        assert!(
            error.to_string().contains("plain file name"),
            "{bad:?}: {error}"
        );
    }
}

#[test]
fn a_participant_apply_that_changes_graph_rows_refuses_and_applies_nothing() {
    // The composed reader copies graph rows without a cut bound, so a
    // participant apply must never change them. Force one (a trigger that
    // rewrites beta's graph row on any fact insert): the apply refuses inside
    // its own transaction and no file shows the batch.
    let cut = fixture();
    rusqlite::Connection::open(cut.root.join("beta.db"))
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER rewrite_graph_row AFTER INSERT ON facts \
             BEGIN UPDATE graphs SET created_at = created_at || 'x'; END;",
        )
        .unwrap();
    let cut = restart(cut);
    let error = as_writer(|| commit(&batch(&cut, "batch-graphs"))).unwrap_err();
    assert!(error.to_string().contains("graph rows"), "{error}");
    let cut = restart(cut);
    let (alpha, beta) = (owner(&cut, A_DATA), owner(&cut, B_DATA));
    // Committed batch: recovery keeps refusing on the same rows, never a
    // partial publish; until then a composed read refuses or shows the old cut.
    let error = recover(&[alpha, beta], "batch-graphs").unwrap_err();
    assert!(error.to_string().contains("graph rows"), "{error}");
    match seen(&cut, &[A_DATA, B_DATA]) {
        Ok(rows) => assert_eq!(rows, both("old")),
        Err(error) => assert!(error.to_string().contains("home"), "{error}"),
    }
}

/// B4 x S3: capture a composition cut over the composed (publication-cut)
/// reader and hand it, with the reads, to `check`.
fn with_composed_cut<T>(
    cut: &Cut,
    graphs: &[&str],
    check: impl FnOnce(&[CapturedRead<'_>], crate::store::composition_cut::CompositionCut) -> T,
) -> T {
    let mut out = None;
    cut.dataset
        .read_attached(graphs, deadline(), |reads, _checkout| {
            let composition = crate::store::composition_cut::CompositionCut::capture(reads)?;
            out = Some(check(reads, composition));
            Ok(())
        })
        .unwrap();
    out.unwrap()
}

#[test]
fn a_composition_cut_names_the_published_head_never_an_unpublished_batch() {
    // Both files applied the batch but its home has not published it: every
    // composed reader sees the old cut, so the cursor must name the old cut.
    let cut = crashed_at(CrashPoint::AfterApply(1));
    let (old, applied) = with_composed_cut(&cut, &[A_DATA, B_DATA], |reads, composition| {
        for read in reads {
            assert!(
                read.published_tx < read.local_tx,
                "fixture: {} must hold a pending batch",
                read.route.graph
            );
            let member = &composition.members()[&read.route.graph];
            assert_eq!(member.local_tx, read.published_tx);
        }
        composition.admit(reads).unwrap();
        assert!(composition.is_at_head(reads), "reads answer at the old cut");
        // A cursor naming the applied (unpublished) head names writes no
        // composed reader can see: it refuses, it is not "at head".
        let mut value = serde_json::to_value(&composition).unwrap();
        for read in reads {
            value["members"][&read.route.graph]["local_tx"] = read.local_tx.into();
        }
        let ahead: crate::store::composition_cut::CompositionCut =
            serde_json::from_value(value).unwrap();
        let error = ahead.admit(reads).unwrap_err().to_string();
        assert!(error.contains("ahead-of-head"), "{error}");
        assert!(!ahead.is_at_head(reads));
        (composition, ahead)
    });
    // Publishing moves the published head: the old cut is still admitted but
    // is now behind head, and the applied coordinate becomes the head.
    let (alpha, beta) = (owner(&cut, A_DATA), owner(&cut, B_DATA));
    recover(&[alpha, beta], "batch-cut").unwrap();
    with_composed_cut(&cut, &[A_DATA, B_DATA], |reads, composition| {
        old.admit(reads).unwrap();
        assert!(!old.is_at_head(reads));
        applied.admit(reads).unwrap();
        assert!(applied.is_at_head(reads));
        assert_eq!(composition, applied);
    });
}

#[test]
fn admit_rechecks_shape_for_a_cut_that_skipped_from_token() {
    let cut = fixture();
    with_composed_cut(&cut, &[A_DATA, B_DATA], |reads, composition| {
        let edit = |f: &dyn Fn(&mut serde_json::Value)| {
            let mut value = serde_json::to_value(&composition).unwrap();
            f(&mut value);
            serde_json::from_value::<crate::store::composition_cut::CompositionCut>(value).unwrap()
        };
        let negative = edit(&|v| v["members"][A_DATA]["local_tx"] = (-1).into());
        let error = negative.admit(reads).unwrap_err().to_string();
        assert!(error.contains("negative local_tx"), "{error}");
        let empty = edit(&|v| v["members"] = serde_json::json!({}));
        let error = empty.admit(&[]).unwrap_err().to_string();
        assert!(error.contains("(empty)"), "{error}");
        let error = composition.admit(&[]).unwrap_err().to_string();
        assert!(error.contains("(empty)"), "{error}");
        let doubled: Vec<CapturedRead<'_>> = [&reads[0], &reads[0], &reads[1]]
            .into_iter()
            .map(|read| CapturedRead {
                route: read.route,
                catalog_revision: read.catalog_revision,
                local_tx: read.local_tx,
                published_tx: read.published_tx,
                store: read.store,
                legacy: read.legacy,
            })
            .collect();
        let error = composition.admit(&doubled).unwrap_err().to_string();
        assert!(error.contains("duplicate selected graph"), "{error}");
        composition.admit(reads).unwrap();
    });
}

#[test]
fn owner_stream_hides_apply_and_requires_delivery_before_nonce() {
    use crate::replicate_source::{Session, StreamRequest};
    use ring::signature::Ed25519KeyPair;
    let cut = crashed_at(CrashPoint::AfterApply(1));
    let doc = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
    let key = Arc::new(crate::signing::SigningIdentity::new(
        Ed25519KeyPair::from_pkcs8(doc.as_ref()).unwrap(),
        "quipu",
    ));
    let mut session =
        cut.dataset
            .read_published(&[B_DATA], deadline(), |read| {
                assert!(read.local_tx > read.published_tx);
                let request = StreamRequest {
                    graphs: vec![B_DATA.into()],
                    context_graphs: vec![],
                    expected_log_epoch: None,
                    expected_store_id: read.route.store_id.clone(),
                    since: 0,
                };
                let (mut session, _) =
                    Session::open(read.store, &request, "session".into(), key).unwrap();
                let (frames, answered) = session.poll_owner(read, 64, Some([1; 16]))?;
                assert!(answered);
                assert!(!frames.iter().any(|f| f.data.contains("\"new\"")));
                assert_eq!(
                    serde_json::from_str::<serde_json::Value>(&frames.last().unwrap().data)
                        .unwrap()["watermark"],
                    read.published_tx
                );
                assert!(session.poll_owner(read, 64, None)?.0.is_empty());
                Ok(session)
            })
            .unwrap();
    #[cfg(feature = "server")]
    let hints = cut.dataset.publication_hints(B_DATA).unwrap();
    recover(&[owner(&cut, A_DATA), owner(&cut, B_DATA)], "batch-cut").unwrap();
    #[cfg(feature = "server")]
    assert!(hints.has_changed().unwrap());
    cut.dataset.read_published(&[B_DATA], deadline(), |read| {
        let (frames,answered)=session.poll_owner(read,1,Some([2;16]))?;
        assert!(!answered);
        assert!(frames.iter().any(|f| f.data.contains("\"new\"")));
        let (frames,answered)=session.poll_owner(read,64,Some([2;16]))?;
        assert!(answered);
        assert_eq!(serde_json::from_str::<serde_json::Value>(&frames.last().unwrap().data).unwrap()["watermark"],read.local_tx);
        Ok(())
    }).unwrap();
}

/// Apply frames that must each be accepted.
fn apply(
    replica: &mut (Store, crate::applier::Applier),
    frames: impl IntoIterator<Item = (&'static str, String)>,
) {
    use crate::applier::Outcome;
    for (event, data) in frames {
        let outcome = replica
            .1
            .apply_frame(&mut replica.0, event, &data, 1)
            .unwrap();
        assert!(
            !matches!(
                outcome,
                Outcome::Refused { .. } | Outcome::Resume { .. } | Outcome::Rebootstrap { .. }
            ),
            "{event}: {outcome:?}"
        );
    }
}

/// The first copy names the published cut, omits an applied write that is not
/// yet published, and the owner stream continues it to the owner's exact facts.
#[test]
fn owner_copy_hides_an_unpublished_apply_and_the_stream_continues_it() {
    use crate::applier::{Applier, live_digest};
    use crate::asof_share::{Limits, OwnerSpool, Request, cut_owner_with_control};
    use crate::replicate_source::{Session, StreamRequest};
    use ring::signature::Ed25519KeyPair;
    let cut = crashed_at(CrashPoint::AfterApply(1));
    let spool = tempfile::tempdir().unwrap();
    let (route, local_tx, published_tx) = cut
        .dataset
        .read_published(&[B_DATA], deadline(), |read| {
            Ok((read.route.clone(), read.local_tx, read.published_tx))
        })
        .unwrap();
    assert!(published_tx < local_tx, "fixture: one apply is unpublished");
    let snapshot = cut
        .dataset
        .snapshot_published(&[B_DATA], deadline(), cut.admission.allocation())
        .unwrap();
    let mut free_reader = false;
    let copy = cut_owner_with_control(
        snapshot,
        &Request {
            graphs: vec![B_DATA.into()],
            context_graphs: vec![],
            tx: None,
            expected_store_id: route.store_id.clone(),
            destination: Default::default(),
        },
        &OwnerSpool::open(spool.path(), &Limits::default()).unwrap(),
        &Limits::default(),
        |seen| {
            if seen == 0 {
                // The owner has one pooled reader; the copy must not hold it.
                cut.dataset
                    .read_published(&[B_DATA], deadline(), |_| Ok(()))?;
                free_reader = true;
            }
            if seen == crate::asof_share::AFTER_READ {
                // Batch recovery publishes and moves the log past the reader.
                recover(&[owner(&cut, A_DATA), owner(&cut, B_DATA)], "batch-cut")?;
                let other = rusqlite::Connection::open(cut.root.join("beta.db"))?;
                let busy: i64 =
                    other.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
                assert_eq!(busy, 0, "the snapshot must end with the scan");
            }
            Ok(())
        },
    )
    .unwrap();
    assert!(free_reader);
    assert_eq!(copy.manifest.source.store_id, route.store_id);
    assert_eq!(copy.manifest.source.log_epoch, route.log_epoch);
    assert_eq!(copy.manifest.watermark_tx, published_tx);
    assert_eq!(copy.manifest.source_head_tx, published_tx);
    let part = std::fs::read_to_string(&copy.spool).unwrap();
    assert!(
        part.contains("\"old\"") && !part.contains("\"new\""),
        "{part}"
    );

    let records: serde_json::Value = serde_json::from_str(part.trim_end()).unwrap();
    let mut replica = {
        let store = Store::open_in_memory().unwrap();
        let applier = Applier::open(&store).unwrap();
        (store, applier)
    };
    let frame = json!({"manifest": copy.manifest, "records": records["records"]}).to_string();
    apply(&mut replica, [("quipu.asof", frame)]);
    let doc = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
    let key = Arc::new(crate::signing::SigningIdentity::new(
        Ed25519KeyPair::from_pkcs8(doc.as_ref()).unwrap(),
        "quipu",
    ));
    replica
        .1
        .trust_stream(&key.public_key_hex(), &copy.manifest.scope_digest);
    let (frames, owner_facts) = cut
        .dataset
        .read_published(&[B_DATA], deadline(), |read| {
            let request = StreamRequest {
                graphs: copy.manifest.scope.clone(),
                context_graphs: vec![],
                expected_log_epoch: Some(copy.manifest.source.log_epoch.clone()),
                expected_store_id: copy.manifest.source.store_id.clone(),
                since: copy.manifest.watermark_tx,
            };
            let (mut session, first) =
                Session::open(read.store, &request, "session".into(), key.clone()).unwrap();
            let (tail, _) = session.poll_owner(read, 64, None)?;
            let frames: Vec<_> = std::iter::once(first).chain(tail).collect();
            Ok((frames, live_digest(read.store)))
        })
        .unwrap();
    assert_eq!(
        frames.iter().filter(|f| f.data.contains("\"new\"")).count(),
        1,
        "the published write arrives once, in the stream"
    );
    assert_ne!(
        live_digest(&replica.0),
        owner_facts,
        "control: a tail is due"
    );
    apply(&mut replica, frames.into_iter().map(|f| (f.event, f.data)));
    assert_eq!(live_digest(&replica.0), owner_facts);
}

/// Write to beta's file until its WAL has grown by at least `bytes`.
fn grow_wal(root: &Path, bytes: u64) {
    let wal = || std::fs::metadata(root.join("beta.db-wal")).map_or(0, |meta| meta.len());
    let other = rusqlite::Connection::open(root.join("beta.db")).unwrap();
    other
        .execute_batch("CREATE TABLE IF NOT EXISTS wal_filler (bytes BLOB)")
        .unwrap();
    let start = wal();
    while wal() - start < bytes {
        other
            .execute("INSERT INTO wal_filler VALUES (zeroblob(65536))", [])
            .unwrap();
    }
}

/// Pin beta, run `before`, then take a cut under `limits` that runs `inside`
/// once it reads. The abort must leave no spool and no snapshot.
fn aborted_owner_copy(
    limits: &crate::asof_share::Limits,
    before: impl FnOnce(&Path),
    inside: impl Fn(&Path),
) -> crate::asof_share::AbortReason {
    use crate::asof_share::{CutError, OwnerSpool, Request, cut_owner_with_control};
    let cut = fixture();
    let dir = tempfile::tempdir().unwrap();
    let spool = OwnerSpool::open(dir.path(), limits).unwrap();
    let snapshot = cut
        .dataset
        .snapshot_published(&[B_DATA], deadline(), cut.admission.allocation())
        .unwrap();
    let request = Request {
        graphs: vec![B_DATA.into()],
        context_graphs: vec![],
        tx: None,
        expected_store_id: snapshot.store().store_id().unwrap(),
        destination: Default::default(),
    };
    before(&cut.root);
    let result = cut_owner_with_control(snapshot, &request, &spool, limits, |seen| {
        if seen == 0 {
            inside(&cut.root);
        }
        Ok(())
    });
    assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none());
    let other = rusqlite::Connection::open(cut.root.join("beta.db")).unwrap();
    let busy: i64 = other
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))
        .unwrap();
    assert_eq!(busy, 0, "the abort must release the snapshot");
    match result {
        Err(CutError::Aborted(reason)) => reason,
        other => panic!("expected an abort, got {other:?}"),
    }
}

/// Time the snapshot was open before the cut began counts, alone and added to
/// the cut's own time.
#[test]
fn owner_copy_time_ceiling_counts_from_the_pin() {
    use std::{thread::sleep, time::Duration};
    let limits = crate::asof_share::Limits {
        read_timeout: Duration::from_secs(1),
        ..Default::default()
    };
    let pause = |millis| move |_: &Path| sleep(Duration::from_millis(millis));
    for (before, inside) in [(1100, 0), (700, 400)] {
        assert_eq!(
            aborted_owner_copy(&limits, pause(before), pause(inside)),
            crate::asof_share::AbortReason::TimeCeiling
        );
    }
}

/// WAL written after the pin and before the cut began counts, alone and added
/// to what is written during the cut.
#[test]
fn owner_copy_wal_ceiling_counts_from_the_pin() {
    const MIB: u64 = 1024 * 1024;
    let limits = crate::asof_share::Limits {
        wal_growth_max_bytes: 2 * MIB,
        ..Default::default()
    };
    let grow = |bytes| move |root: &Path| grow_wal(root, bytes);
    for (before, inside) in [(3 * MIB, 0), (3 * MIB / 2, MIB)] {
        assert_eq!(
            aborted_owner_copy(&limits, grow(before), grow(inside)),
            crate::asof_share::AbortReason::WalCeiling
        );
    }
}
