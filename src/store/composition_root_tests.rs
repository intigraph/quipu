//! ROOT WAL snapshots overlap uncommitted publishes without weakening cuts.
use super::*;

#[test]
fn uncommitted_root_publish_keeps_old_cut_and_routed_update_completes() {
    let m = matrix();
    let mut writer = m.dataset.legacy.writer.lock();
    let committed = writer.latest_tx_id().unwrap();
    writer.conn.execute_batch("SAVEPOINT long_publish").unwrap();
    write(
        &mut writer,
        ROOT_GRAPH_IRI,
        "<urn:uncommitted> <urn:tracks> <urn:reference> .",
    );
    assert!(writer.latest_tx_id().unwrap() > committed);
    let graphs = [ROOT_GRAPH_IRI, APP];
    let query = "SELECT ?s WHERE { ?s <urn:tracks> ?o } ORDER BY ?s";
    let old = run_central(&m, &graphs, query).unwrap();
    assert_eq!(values(&old, "s"), ["urn:service"]);
    // A routed item delta completes before ROOT releases its actual SQL write.
    m.dataset.routed[APP]
        .update(&[APP.to_owned()].into(), |store| {
            write(store, APP, "<urn:item> <urn:title> \"updated\" .");
            Ok(())
        })
        .unwrap();
    let updated = run_central(
        &m,
        &graphs,
        "SELECT ?title WHERE { GRAPH <urn:application> { <urn:item> <urn:title> ?title } }",
    )
    .unwrap();
    assert_eq!(values(&updated, "title"), ["updated"]);
    writer.conn.execute_batch("RELEASE long_publish").unwrap();
    drop(writer);
    let new = run_central(&m, &graphs, query).unwrap();
    assert_eq!(values(&new, "s"), ["urn:service", "urn:uncommitted"]);
}

#[test]
fn root_commit_between_captures_refuses_and_checkout_is_reusable() {
    let m = matrix();
    let checkout = std::cell::RefCell::new(m.dataset.composition_checkout().unwrap());
    let result = m.dataset.read_inner(
        &[ROOT_GRAPH_IRI],
        deadline(),
        true,
        |reads| {
            // The owner snapshot has the old head; force a commit before ATTACH.
            write(
                &mut m.dataset.legacy.writer.lock(),
                ROOT_GRAPH_IRI,
                "<urn:raced> <urn:tracks> <urn:reference> .",
            );
            let mut checkout = checkout.borrow_mut();
            checkout.begin(&[])?;
            checkout.verify_legacy_cut(reads)
        },
        |_| -> Result<()> { panic!("mixed ROOT cuts reached evaluation") },
    );
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("legacy committed cut changed")
    );
    drop(checkout);
    assert_eq!(m.dataset.composition_idle(), 1);
    let result = run_central(
        &m,
        &[ROOT_GRAPH_IRI, APP],
        "SELECT ?s WHERE { ?s <urn:tracks> ?o } ORDER BY ?s",
    )
    .unwrap();
    assert_eq!(values(&result, "s"), ["urn:raced", "urn:service"]);
}

#[test]
fn root_commit_after_attach_keeps_both_snapshots_at_old_cut() {
    let m = matrix();
    let checkout = std::cell::RefCell::new(m.dataset.composition_checkout().unwrap());
    m.dataset
        .read_inner(
            &[ROOT_GRAPH_IRI],
            deadline(),
            true,
            |reads| {
                let mut checkout = checkout.borrow_mut();
                checkout.begin(&[])?;
                write(
                    &mut m.dataset.legacy.writer.lock(),
                    ROOT_GRAPH_IRI,
                    "<urn:later> <urn:tracks> <urn:reference> .",
                );
                checkout.verify_legacy_cut(reads)
            },
            |reads| {
                assert!(reads[0].store.lookup("urn:later")?.is_none());
                let mut checkout = checkout.borrow_mut();
                let store = checkout.take_store();
                assert!(store.lookup("urn:later")?.is_none());
                checkout.restore(store);
                Ok(())
            },
        )
        .unwrap();
}
