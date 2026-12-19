//! Preview parity, stale/invalid decisions, graph qualification and exact retries.
use super::*;
use crate::store::graph_owner::mini_fork::merge::decisions::{
    Choice, DecisionFile, PortableDecision,
};

fn preview(p: &Pair, req: &MergeRequest<'_>) -> MergePreview {
    // Non-cold helper lets the fixture retain its local writer. Public cold
    // acceptance is exercised separately with a closed file.
    super::super::preview::preview(&p.home.catalog, &p.home.legacy, &p.path, req, false).unwrap()
}

fn conflict_pair(dir: &Path) -> Pair {
    pair(
        dir,
        &[a("urn:x", ONE, "a", T0)],
        &[r("urn:x", ONE, "a"), a("urn:x", ONE, "b", TO)],
        &[r("urn:x", ONE, "a"), a("urn:x", ONE, "c", TT)],
    )
}

fn file(plan: &MergePreview) -> DecisionFile {
    DecisionFile {
        version: 1,
        plan_digest: plan.plan_digest.clone(),
        reviewer: "reviewer".into(),
        decisions: vec![PortableDecision {
            graph: ROOT_GRAPH_IRI.into(),
            subject: "urn:x".into(),
            predicate: ONE.into(),
            choice: Choice::Theirs,
        }],
    }
}

fn portable_merge(p: &mut Pair, f: &DecisionFile) -> Result<MergeBack> {
    super::super::merge(
        &mut p.home.legacy,
        &p.home.catalog,
        &p.path,
        &request(),
        false,
        Some(f),
    )
}

#[test]
fn preview_matches_shared_planner_and_merge_for_all_undecided_oracle_cases() {
    for c in oracle_cases().into_iter().filter(|c| c.decide.is_none()) {
        let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
        let mut p = pair(dir.path(), &c.base, &c.ours, &c.theirs);
        let mode = match c.mode {
            Mode::Atomic => MergeMode::Atomic,
            Mode::PartialEntity => MergeMode::PartialEntity,
            Mode::PartialSlot => MergeMode::PartialSlot,
        };
        let req = MergeRequest { mode, ..request() };
        let before = footprint(&p.home.legacy);
        let count: i64 = p
            .home
            .legacy
            .conn
            .query_row("SELECT count(*) FROM terms", [], |r| r.get(0))
            .unwrap();
        let plan = preview(&p, &req);
        assert_eq!(footprint(&p.home.legacy), before);
        assert_eq!(
            p.home
                .legacy
                .conn
                .query_row("SELECT count(*) FROM terms", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            count
        );
        assert_eq!(plan.plan_digest, preview(&p, &req).plan_digest);
        let entry = mini_fork_entry(&p.home.legacy, "agent-a").unwrap().unwrap();
        let (_, _, native) = plan_member(
            &p.home.legacy,
            p.mini.store(),
            ROOT_GRAPH_IRI,
            (&MergeBase::Home, entry.base.local_tx),
            None,
            c.mode,
            Some(TD),
        )
        .unwrap();
        assert_eq!(
            serde_json::to_value(&native.conflicts).unwrap(),
            serde_json::to_value(plan.conflicts.iter().map(|c| &c.record).collect::<Vec<_>>())
                .unwrap(),
            "{}",
            c.name
        );
        assert_eq!(
            (plan.receive_count, plan.decide_count, plan.held),
            (native.receive.len(), native.decide.len(), native.held),
            "{}",
            c.name
        );
        match merge_on_legacy(&p.home.catalog, &mut p.home.legacy, &p.path, &req).unwrap() {
            MergeBack::Conflicts(conflicts) => assert_eq!(
                serde_json::to_value(conflicts).unwrap(),
                serde_json::to_value(plan.conflicts.iter().map(|c| &c.record).collect::<Vec<_>>())
                    .unwrap()
            ),
            MergeBack::Merged(receipt) => {
                assert_eq!(receipt.held, plan.held);
                let datums = |txs: &[i64]| -> usize {
                    usize::try_from(
                        txs.iter()
                            .filter(|tx| **tx > 0)
                            .map(|tx| {
                                p.home
                                    .legacy
                                    .conn
                                    .query_row(
                                        "SELECT count(*) FROM facts WHERE tx=?1",
                                        [tx],
                                        |r| r.get::<_, i64>(0),
                                    )
                                    .unwrap()
                            })
                            .sum::<i64>(),
                    )
                    .unwrap()
                };
                assert_eq!(
                    datums(&receipt.receive_tx),
                    plan.receive_count,
                    "{}",
                    c.name
                );
                assert_eq!(datums(&receipt.decide_tx), plan.decide_count, "{}", c.name);
            }
            MergeBack::AlreadyApplied(receipt) => panic!("unexpected retry {receipt:?}"),
            #[cfg(feature = "shacl")]
            MergeBack::Refused(feedback) => panic!("unexpected shape refusal {feedback:?}"),
        }
    }
}

#[test]
fn new_terms_preview_without_dictionary_writes_even_with_sqlite_writer_held() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let mut p = c1a(dir.path());
    // Unlike pair's oracle setup, this term exists only in the mini dictionary.
    let e = p.mini.store().intern("urn:only-mini").unwrap();
    let a = p.mini.store().intern("urn:new-predicate").unwrap();
    let v = p.mini.store().intern("urn:new-object").unwrap();
    p.mini
        .transact(
            ROOT_GRAPH_IRI,
            &[Datum {
                entity: e,
                attribute: a,
                value: Value::Ref(v),
                valid_from: TT.into(),
                valid_to: None,
                op: Op::Assert,
            }],
            TT,
            None,
        )
        .unwrap();
    p.home.legacy.conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    let reader =
        Store::open_read_only(p.home._dir.path().join("legacy.db").to_str().unwrap()).unwrap();
    let plan = super::super::preview::preview(&p.home.catalog, &reader, &p.path, &request(), false)
        .unwrap();
    for iri in ["urn:only-mini", "urn:new-predicate", "urn:new-object"] {
        assert!(plan.new_terms.contains(iri));
        assert!(p.home.legacy.lookup(iri).unwrap().is_none());
    }
    p.home.legacy.conn.execute_batch("ROLLBACK").unwrap();
    let MergeBack::Merged(receipt) =
        merge_on_legacy(&p.home.catalog, &mut p.home.legacy, &p.path, &request()).unwrap()
    else {
        panic!()
    };
    assert_eq!(receipt.held, plan.held);
    assert!(p.home.legacy.lookup("urn:only-mini").unwrap().is_some());
}

#[test]
fn portable_stale_and_nonconflict_decisions_refuse_then_repeat_is_already_applied() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let mut p = conflict_pair(dir.path());
    let plan = preview(&p, &request());
    let good = file(&plan);
    let before = footprint(&p.home.legacy);
    let mut bad = good.clone();
    bad.plan_digest = format!("sha256:{}", "0".repeat(64));
    assert!(
        portable_merge(&mut p, &bad)
            .unwrap_err()
            .to_string()
            .contains("stale plan_digest")
    );
    assert_eq!(footprint(&p.home.legacy), before);
    bad = good.clone();
    bad.decisions[0].predicate = MANY.into();
    let error = portable_merge(&mut p, &bad).unwrap_err();
    assert!(error.to_string().contains("not in conflict"), "{error:?}");
    assert_eq!(footprint(&p.home.legacy), before);
    let MergeBack::Merged(first) = portable_merge(&mut p, &good).unwrap() else {
        panic!()
    };
    let after = footprint(&p.home.legacy);
    assert!(
        matches!(portable_merge(&mut p,&good).unwrap(),MergeBack::AlreadyApplied(r) if r==first)
    );
    assert_eq!(footprint(&p.home.legacy), after);
    // Exact reconciliation no longer needs the frozen mini file or current plan.
    let cursor = super::super::super::local::StoreCursor::head(p.mini.store()).unwrap();
    let key = receipt::ReceiptKey::with_decisions(&cursor, &request(), &good).unwrap();
    assert_eq!(
        receipt::lookup_on_legacy(&p.home.catalog, &p.home.legacy, &key).unwrap(),
        Some(first)
    );
}

#[test]
fn changed_home_or_mini_or_mode_or_timestamp_invalidates_digest() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let mut p = conflict_pair(dir.path());
    let f = file(&preview(&p, &request()));
    assert_ne!(
        f.plan_digest,
        preview(
            &p,
            &MergeRequest {
                mode: MergeMode::PartialSlot,
                ..request()
            }
        )
        .plan_digest
    );
    assert_ne!(
        f.plan_digest,
        preview(
            &p,
            &MergeRequest {
                timestamp: "2026-07-01T00:00:00Z",
                ..request()
            }
        )
        .plan_digest
    );
    write_home(&mut p.home.legacy, 0, &[a("urn:y", MANY, "new", TO)], TO);
    let error = portable_merge(&mut p, &f).unwrap_err();
    assert!(error.to_string().contains("stale"), "{error:?}");
    let f = file(&preview(&p, &request()));
    let d = datums(p.mini.store(), &[a("urn:z", MANY, "new", TT)]);
    p.mini.transact(ROOT_GRAPH_IRI, &d, TT, None).unwrap();
    let error = portable_merge(&mut p, &f).unwrap_err();
    assert!(error.to_string().contains("stale"), "{error:?}");
}

#[test]
fn decision_schema_rejects_duplicates_unknown_versions_and_nonportable_subjects() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let p = conflict_pair(dir.path());
    let good = file(&preview(&p, &request()));
    let mut bad = good.clone();
    bad.version = 2;
    assert!(bad.digest().is_err());
    let mut bad = good.clone();
    bad.decisions.push(bad.decisions[0].clone());
    assert!(bad.digest().is_err());
    let mut bad = good.clone();
    bad.decisions[0].subject = "_:blank".into();
    assert!(bad.digest().is_err());
    let mut bad = good.clone();
    bad.decisions[0].graph = "relative".into();
    assert!(bad.digest().is_err());
    let mut bad = good;
    bad.reviewer.clear();
    assert!(bad.digest().is_err());
}

#[test]
fn routed_snapshot_never_takes_writer_and_decisions_stay_in_their_graph() {
    use crate::store::graph_owner::mini_fork::tests::{DATA, PROV};
    let h = home();
    {
        let mut writer = h.owner.owner.writer.owned().unwrap();
        writer
            .ownership_operation(|s| s.load_shapes("home-shapes", SHAPES, FROM))
            .unwrap();
        for (graph, base) in [(DATA, "a-data"), (PROV, "a-prov")] {
            let g = writer.committed_graph_id(graph).unwrap().unwrap();
            write_home(&mut writer, g, &[a("urn:x", ONE, base, T0)], T0);
        }
    }
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let path = dir.path().join("mini.db");
    let mut mini = h
        .owner
        .materialize_mini_quipu(
            &MaterializeSpec {
                base_row_budget: 10_000,
                name: "agent-a".into(),
                created_at: FROM.into(),
                members: [DATA, PROV]
                    .into_iter()
                    .map(|g| MiniForkMember {
                        iri: g.into(),
                        role: MemberRole::Writable,
                    })
                    .collect(),
            },
            &path,
        )
        .unwrap();
    {
        let mut writer = h.owner.owner.writer.owned().unwrap();
        for (graph, base) in [(DATA, "a-data"), (PROV, "a-prov")] {
            let g = writer.committed_graph_id(graph).unwrap().unwrap();
            write_home(
                &mut writer,
                g,
                &[r("urn:x", ONE, base), a("urn:x", ONE, "b", TO)],
                TO,
            );
            let d = datums(
                mini.store(),
                &[r("urn:x", ONE, base), a("urn:x", ONE, "c", TT)],
            );
            mini.transact(graph, &d, TT, None).unwrap();
        }
    }
    drop(mini);
    let writer = h.owner.owner.writer.owned().unwrap();
    // This mutex is deliberately held: any writer fallback would deadlock.
    let plan = h.owner.preview_mini_quipu_cold(&path, &request()).unwrap();
    assert_eq!(plan.conflicts.len(), 2);
    assert_eq!(plan.receive_count, 0);
    let mut choices = DecisionFile {
        version: 1,
        plan_digest: plan.plan_digest.clone(),
        reviewer: "reviewer".into(),
        decisions: Vec::new(),
    };
    for (graph, choice) in [(DATA, Choice::Ours), (PROV, Choice::Theirs)] {
        choices.decisions.push(PortableDecision {
            graph: graph.into(),
            subject: "urn:x".into(),
            predicate: ONE.into(),
            choice,
        });
    }
    let digest = choices.digest().unwrap();
    choices.decisions.reverse();
    assert_eq!(choices.digest().unwrap(), digest);
    drop(writer);
    let MergeBack::Merged(first) = h
        .owner
        .merge_mini_quipu_cold_with_decisions(&path, &request(), &choices)
        .unwrap()
    else {
        panic!()
    };
    h.owner
        .owner
        .read(|s| {
            for (graph, value) in [(DATA, "b"), (PROV, "c")] {
                let g = s.committed_graph_id(graph)?.unwrap();
                let facts = s.current_facts_in_graph(g)?;
                let e = s.lookup("urn:x")?.unwrap();
                let a = s.lookup(ONE)?.unwrap();
                assert_eq!(
                    facts
                        .iter()
                        .filter(|f| f.entity == e && f.attribute == a)
                        .map(|f| f.value.clone())
                        .collect::<Vec<_>>(),
                    vec![Value::Str(value.into())]
                );
            }
            Ok(())
        })
        .unwrap();
    assert!(
        matches!(h.owner.merge_mini_quipu_cold_with_decisions(&path,&request(),&choices).unwrap(),MergeBack::AlreadyApplied(r) if r==first)
    );
}

#[test]
fn transient_type_and_predicate_terms_obey_current_home_shape_bounds() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let mut p = c1a(dir.path());
    let s = p.mini.store();
    let e = s.intern("urn:new-subject").unwrap();
    let a = s.intern("urn:new-path").unwrap();
    let rdf_type = s.intern(crate::namespace::RDF_TYPE).unwrap();
    let class = s.intern("urn:new-class").unwrap();
    let datum = |attribute, value| Datum {
        entity: e,
        attribute,
        value,
        valid_from: TT.into(),
        valid_to: None,
        op: Op::Assert,
    };
    p.mini
        .transact(
            ROOT_GRAPH_IRI,
            &[
                datum(rdf_type, Value::Ref(class)),
                datum(a, Value::Str("one".into())),
                datum(a, Value::Str("two".into())),
            ],
            TT,
            None,
        )
        .unwrap();
    p.home.legacy.ownership_operation(|s|s.load_shapes("new-home-shape", "@prefix sh: <http://www.w3.org/ns/shacl#> . <urn:new-shape> a sh:NodeShape ; sh:targetClass <urn:new-class> ; sh:property [ sh:path <urn:new-path> ; sh:maxCount 1 ] .",TO)).unwrap();
    assert!(p.home.legacy.lookup("urn:new-class").unwrap().is_none());
    let plan = preview(&p, &request());
    assert_eq!(plan.conflicts.len(), 1);
    assert_eq!(plan.conflicts[0].record.subject, "<urn:new-subject>");
    assert_eq!(plan.conflicts[0].record.predicate, "urn:new-path");
    assert!(p.home.legacy.lookup("urn:new-class").unwrap().is_none());
    let MergeBack::Conflicts(conflicts) =
        merge_on_legacy(&p.home.catalog, &mut p.home.legacy, &p.path, &request()).unwrap()
    else {
        panic!()
    };
    assert_eq!(
        serde_json::to_value(conflicts).unwrap(),
        serde_json::to_value(plan.conflicts.iter().map(|c| &c.record).collect::<Vec<_>>()).unwrap()
    );
}
