//! Shape admission precedes planning and all home effects.
use super::*;
use crate::mini_quipu_refusal::Refusal;

const CHANGED: &str = "@prefix sh: <http://www.w3.org/ns/shacl#> .
<urn:changed-shape> a sh:NodeShape ; sh:targetSubjectsOf <urn:many> ;
  sh:property [ sh:path <urn:many> ; sh:maxCount 2 ] .";

fn change_shapes(p: &Pair) {
    let mut writer = Store::open(p.path.to_str().unwrap()).unwrap();
    writer.load_shapes("changed", CHANGED, TD).unwrap();
}

#[test]
fn shape_pin_drift_refuses_preview_and_merge_without_home_effects() {
    for cold in [false, true] {
        let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
        let p = c1a(dir.path());
        change_shapes(&p);
        drop(p.mini);
        let mut home = p.home;
        let home_path = home._dir.path().join("legacy.db");
        let bytes = std::fs::read(&home_path).unwrap();
        let before = footprint(&home.legacy);
        let changes = home.legacy.conn.total_changes();
        let preview =
            super::super::preview::preview(&home.catalog, &home.legacy, &p.path, &request(), cold)
                .unwrap_err();
        assert_eq!(preview.mini_quipu_refusal(), Some(Refusal::ShapePinDrift));
        let merge = super::super::merge(
            &mut home.legacy,
            &home.catalog,
            &p.path,
            &request(),
            cold,
            None,
        )
        .unwrap_err();
        assert_eq!(merge.mini_quipu_refusal(), Some(Refusal::ShapePinDrift));
        assert_eq!(footprint(&home.legacy), before);
        assert_eq!(home.legacy.conn.total_changes(), changes);
        assert_eq!(std::fs::read(home_path).unwrap(), bytes);
        assert!(!super::super::super::has_table(&home.legacy, "mini_quipu_merges").unwrap());
    }
}

#[test]
fn unchanged_shape_pin_still_previews_and_merges_cold() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let p = c1a(dir.path());
    drop(p.mini);
    let mut home = p.home;
    let plan = super::super::preview::preview_cold_on_legacy(
        &home.catalog,
        &home.legacy,
        &p.path,
        &request(),
    )
    .unwrap();
    assert!(plan.receive_count > 0);
    assert!(matches!(
        super::super::merge_cold_on_legacy(&home.catalog, &mut home.legacy, &p.path, &request(),)
            .unwrap(),
        MergeBack::Merged(_)
    ));
}

#[test]
fn shape_pin_and_plan_reads_share_the_admitted_snapshot() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let mut p = c1a(dir.path());
    let entry = p.mini.entry().clone();
    let mini = open_theirs(&p.path, &entry, false).unwrap();
    let before = super::super::preview::build(&p.home.legacy, &mini, &entry, &request()).unwrap();
    let head = mini.latest_tx_id().unwrap();
    drop(mini);
    let path = p.path.clone();
    let mini = super::super::plan::open_theirs_with(&path, &entry, false, || {
        change_shapes(&p);
        let d = datums(p.mini.store(), &[a("urn:new", MANY, "later", TD)]);
        p.mini.transact(ROOT_GRAPH_IRI, &d, TD, None).unwrap();
    })
    .unwrap();
    assert!(p.mini.store().latest_tx_id().unwrap() > head);
    assert_eq!(mini.latest_tx_id().unwrap(), head);
    assert_eq!(
        super::super::super::base::shapes_hash(&mini, head).unwrap(),
        entry.shapes_hash
    );
    let after = super::super::preview::build(&p.home.legacy, &mini, &entry, &request()).unwrap();
    assert_eq!(
        serde_json::to_value(before).unwrap(),
        serde_json::to_value(after).unwrap()
    );
    let error = open_theirs(&p.path, &entry, false)
        .err()
        .expect("fresh snapshot must refuse drift");
    assert_eq!(error.mini_quipu_refusal(), Some(Refusal::ShapePinDrift));
}
