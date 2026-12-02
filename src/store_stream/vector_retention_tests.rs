//! A replica must retain the same historical completeness fence as its source.
use super::*;
use crate::Store;
use crate::applier::Applier;
use crate::store_replica::{
    FullStoreManifest, SnapshotTrust, manifest_hash, sign_revision, sign_snapshot,
};

#[test]
fn vector_history_cutoff_survives_snapshot_and_metadata_only_journal_tail() {
    let source = Store::open_in_memory().unwrap();
    // Even a pass deleting zero vectors advances the coverage fence.
    assert_eq!(
        source
            .prune_superseded_vectors(30, "2026-02-01T00:00:00Z", 10)
            .unwrap(),
        0
    );
    initialize(&source).unwrap();
    let mut spool = Vec::new();
    let receipt = write_snapshot(&source, &mut spool, 1024 * 1024).unwrap();
    assert!(
        receipt
            .header
            .catalog
            .iter()
            .any(|table| table.name == "vector_retention_state")
    );
    let manifest =
        FullStoreManifest::new(receipt.header, receipt.sha256, receipt.rows, receipt.bytes);
    let folder = tempfile::tempdir().unwrap();
    let key = crate::signing::SigningIdentity::load(&folder.path().join("fixture-key"), "fixture")
        .unwrap();
    let trust = SnapshotTrust {
        public_key_hex: key.public_key_hex(),
        source: manifest.header.source.clone(),
        journal_generation: manifest.header.journal.generation.clone(),
        catalog_digest: manifest.header.journal.catalog_digest.clone(),
        manifest_sha256: manifest_hash(&manifest).unwrap(),
    };
    let mut replica = Store::open_in_memory().unwrap();
    let mut applier = Applier::open(&replica).unwrap();
    applier.require_logical_store(trust).unwrap();
    applier
        .bootstrap_logical_store(
            &mut replica,
            &manifest,
            &sign_snapshot(&manifest, &key).unwrap(),
            spool
                .split_inclusive(|byte| *byte == b'\n')
                .map(|line| Ok(line.to_vec())),
        )
        .unwrap();
    assert!(
        replica
            .ensure_vector_history_at(Some("2026-01-01T00:00:00Z"))
            .is_err()
    );
    assert!(
        replica
            .ensure_vector_history_at(Some("2026-01-15T00:00:00Z"))
            .is_ok()
    );

    let head = source.latest_tx_id().unwrap();
    source
        .prune_superseded_vectors(30, "2026-03-01T00:00:00Z", 10)
        .unwrap();
    assert_eq!(source.latest_tx_id().unwrap(), head);
    let tail = read_revision(&source, applier.logical_revision().unwrap(), 100).unwrap();
    assert!(
        tail.changes
            .iter()
            .any(|change| change.table == "vector_retention_state")
    );
    applier
        .apply_logical_revision(&mut replica, &tail, &sign_revision(&tail, &key).unwrap())
        .unwrap();
    assert!(
        replica
            .ensure_vector_history_at(Some("2026-01-15T00:00:00Z"))
            .is_err()
    );
    assert!(
        replica
            .ensure_vector_history_at(Some("2026-02-01T00:00:00Z"))
            .is_ok()
    );
    assert!(replica.ensure_vector_history_at(None).is_ok());
}
