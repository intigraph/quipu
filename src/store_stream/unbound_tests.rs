use super::*;
use crate::Store;
use crate::applier::{Applier, Outcome};
use crate::store::graph_owner::mini_fork::local::unbound::{self, UnboundMini};
use crate::store_replica::{FullStoreManifest, SnapshotTrust, manifest_hash, sign_snapshot};

#[test]
fn populated_unbound_mini_reconstruction_does_not_inherit_proposal_authority() {
    let folder = tempfile::tempdir().unwrap();
    let minis = folder.path().join("minis");
    std::fs::create_dir(&minis).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&minis, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let time = "2026-01-01T00:00:00Z";
    let graphs = vec!["urn:proposal:one".into(), "urn:proposal:two".into()];
    let mut mini =
        UnboundMini::create(&minis, "source.db", "local", "seat", &graphs, time).unwrap();
    let datum = crate::store::Datum {
        entity: mini.store().intern("urn:proposal:item").unwrap(),
        attribute: mini.store().intern("urn:proposal:value").unwrap(),
        value: crate::types::Value::Str("proposed".into()),
        valid_from: time.into(),
        valid_to: None,
        op: crate::types::Op::Assert,
    };
    mini.transact(&graphs[0], &[datum], time, None).unwrap();
    for (table, expected) in [("mini_quipu_unbound", 1), ("mini_quipu_proposal_graphs", 2)] {
        let count: i64 = mini
            .store()
            .conn
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, expected, "populated source {table}");
    }
    drop(mini);
    assert_eq!(unbound::list(&minis, "local").unwrap().len(), 1);
    let mini = UnboundMini::open(&minis.join("source.db"), "local", "seat").unwrap();
    initialize(mini.store()).unwrap();
    let mut spool = Vec::new();
    let receipt = write_snapshot(mini.store(), &mut spool, 1024 * 1024).unwrap();
    for table in ["mini_quipu_unbound", "mini_quipu_proposal_graphs"] {
        assert!(
            !receipt
                .header
                .catalog
                .iter()
                .any(|entry| entry.name == table)
        );
        for line in spool
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
        {
            let record: serde_json::Value = serde_json::from_slice(line).unwrap();
            assert_ne!(
                record.get("table").and_then(|value| value.as_str()),
                Some(table)
            );
        }
    }
    let manifest =
        FullStoreManifest::new(receipt.header, receipt.sha256, receipt.rows, receipt.bytes);
    let key = crate::signing::SigningIdentity::load(&folder.path().join("fixture-key"), "fixture")
        .unwrap();
    let trust = SnapshotTrust {
        public_key_hex: key.public_key_hex(),
        source: manifest.header.source.clone(),
        journal_generation: manifest.header.journal.generation.clone(),
        catalog_digest: manifest.header.journal.catalog_digest.clone(),
        manifest_sha256: manifest_hash(&manifest).unwrap(),
    };
    let receiver = folder.path().join("receiver");
    std::fs::create_dir(&receiver).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&receiver, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let path = receiver.join("copy.db");
    let mut reconstructed = Store::open(path.to_str().unwrap()).unwrap();
    let mut applier = Applier::open(&reconstructed).unwrap();
    applier.require_logical_store(trust).unwrap();
    let signature = sign_snapshot(&manifest, &key).unwrap();
    assert!(matches!(
        applier
            .bootstrap_logical_store(
                &mut reconstructed,
                &manifest,
                &signature,
                spool
                    .split_inclusive(|byte| *byte == b'\n')
                    .map(|line| Ok(line.to_vec())),
            )
            .unwrap(),
        Outcome::Bootstrapped { .. }
    ));
    let facts: i64 = reconstructed
        .conn
        .query_row("SELECT count(*) FROM facts", [], |r| r.get(0))
        .unwrap();
    assert!(facts > 0, "proposal content actually reconstructed");
    for table in ["mini_quipu_unbound", "mini_quipu_proposal_graphs"] {
        let count: i64 = reconstructed
            .conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?1",
                [table],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 0, "receiver must not inherit {table}");
    }
    drop(applier);
    drop(reconstructed);
    assert!(unbound::list(&receiver, "local").unwrap().is_empty());
    assert!(UnboundMini::open_read_only(&path, "local", "seat").is_err());
    assert!(UnboundMini::open(&path, "local", "seat").is_err());
}
