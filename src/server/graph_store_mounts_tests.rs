//! Mixed deltas must refuse before any home graph commits.
use std::sync::Arc;

use quipu::{
    Store,
    config::{GraphStoreConfig, QuipuConfig},
};

const GRAPH: &str = "https://example.org/graphs/library";

#[test]
fn graph_store_mounts_mixed_updates_refuse_without_partial_home_writes() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home.db");
    let path = dir.path().join("library.db");
    let source = Store::create_in_space(path.to_str().unwrap(), 1).unwrap();
    source.graph_create(GRAPH).unwrap();
    let config = QuipuConfig {
        graph_stores: vec![GraphStoreConfig {
            graph: GRAPH.into(),
            path,
            alias: "library".into(),
        }],
        ..QuipuConfig::default()
    };
    let store = quipu::open_with_configured_attachments(home.to_str().unwrap(), &config).unwrap();
    let shared = Arc::new(crate::StoreHandle::writer_only(store));
    let before = shared.lock().latest_tx_id().unwrap();
    for force_full in [false, true] {
        for delta in [
            format!(
                "INSERT DATA {{ <urn:local> <urn:p> 'local' . GRAPH <{GRAPH}> {{ <urn:remote> <urn:p> 'remote' }} }}"
            ),
            format!(
                "INSERT DATA {{ GRAPH <urn:local-graph> {{ <urn:local> <urn:p> 'local' }} GRAPH <{GRAPH}> {{ <urn:remote> <urn:p> 'remote' }} }}"
            ),
        ] {
            let error = super::super::apply_update_as(&shared, &delta, force_full)
                .err()
                .expect("owned update must refuse");
            assert!(
                format!("{error:?}")
                    .contains(&format!("graph {GRAPH} is owned by graph store library")),
                "{error:?}"
            );
            let store = shared.lock();
            assert_eq!(store.latest_tx_id().unwrap(), before);
            assert!(store.lookup("urn:local").unwrap().is_none());
            assert!(store.lookup("urn:remote").unwrap().is_none());
            assert!(store.lookup("urn:local-graph").unwrap().is_none());
        }
    }
}
