use super::*;
use crate::applier::{Applier, Outcome};
use crate::store_replica::{SnapshotTrust, manifest_hash};
use std::io::Cursor;

fn key(dir: &tempfile::TempDir, name: &str) -> SigningIdentity {
    SigningIdentity::load(&dir.path().join(name), "private fixture").unwrap()
}

fn admit(signed: &SignedSnapshot, key: &SigningIdentity) -> SnapshotTrust {
    SnapshotTrust {
        public_key_hex: key.public_key_hex(),
        source: signed.manifest.header.source.clone(),
        journal_generation: signed.manifest.header.journal.generation.clone(),
        catalog_digest: signed.manifest.header.journal.catalog_digest.clone(),
        manifest_sha256: manifest_hash(&signed.manifest).unwrap(),
    }
}

#[test]
fn vector_cache_state_is_local_to_snapshot_bootstrap_and_journal() {
    for source_has_cache in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let key = key(&dir, "key");
        let source = Store::open_in_memory().unwrap();
        if source_has_cache {
            source
                .conn
                .execute_batch("UPDATE vector_cache_state SET epoch=41, high_water=123 WHERE id=1")
                .unwrap();
        } else {
            // Older sources need no cache metadata to reconstruct content.
            source
                .conn
                .execute_batch("DROP TABLE vector_cache_state")
                .unwrap();
        }
        source.graph_create("urn:test:initial").unwrap();
        source
            .conn
            .execute_batch("INSERT INTO search_graph_members VALUES(-41,-123)")
            .unwrap();
        crate::store_stream::initialize(&source).unwrap();
        let mut spool = Vec::new();
        let signed = snapshot(&source, &key, &mut spool, 4 * 1024 * 1024).unwrap();
        assert!(!signed.manifest.header.catalog.iter().any(|table| matches!(
            table.name.as_str(),
            "vector_cache_state" | "search_graph_members"
        )));
        assert!(!String::from_utf8_lossy(&spool).contains("vector_cache_state"));
        assert!(!String::from_utf8_lossy(&spool).contains("search_graph_members"));
        let mut destination = Store::open_in_memory().unwrap();
        let mut applier = Applier::open(&destination).unwrap();
        applier.require_logical_store(admit(&signed, &key)).unwrap();
        crate::logical_io::bootstrap(
            &mut applier,
            &mut destination,
            &signed.manifest,
            &signed.signature,
            Cursor::new(&spool),
            signed.manifest.bytes,
        )
        .unwrap();
        assert_eq!(
            destination
                .conn
                .query_row(
                    "SELECT count(*) FROM search_graph_members WHERE g=-41",
                    [],
                    |row| row.get::<_, i64>(0),
                )
                .unwrap(),
            0
        );
        assert_eq!(
            destination
                .conn
                .query_row(
                    "SELECT epoch, high_water FROM vector_cache_state WHERE id=1",
                    [],
                    |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
                )
                .unwrap(),
            (0, 0)
        );
        let since = applier.logical_revision().unwrap();
        source
            .conn
            .execute_batch("DELETE FROM search_graph_members WHERE g=-41")
            .unwrap();
        assert!(
            crate::store_stream::read_revision(&source, since, 100)
                .unwrap()
                .changes
                .is_empty()
        );
        if source_has_cache {
            source
                .conn
                .execute_batch("UPDATE vector_cache_state SET epoch=99, high_water=456 WHERE id=1")
                .unwrap();
            assert!(
                crate::store_stream::read_revision(&source, since, 100)
                    .unwrap()
                    .changes
                    .is_empty()
            );
        }
        source.graph_create("urn:test:metadata-only").unwrap();
        let tail = crate::store_stream::read_revision(&source, since, 100).unwrap();
        assert!(!tail.changes.is_empty());
        assert!(!tail.changes.iter().any(|change| matches!(
            change.table.as_str(),
            "vector_cache_state" | "search_graph_members"
        )));
        let mut wire = Vec::new();
        revision(&source, &key, since, 100, MAX_LINE_BYTES, &mut wire).unwrap();
        assert!(matches!(
            crate::logical_io::revision(&mut applier, &mut destination, &mut Cursor::new(&wire),)
                .unwrap(),
            Some(Outcome::Applied { .. })
        ));
        assert_eq!(
            destination
                .conn
                .query_row(
                    "SELECT epoch, high_water FROM vector_cache_state WHERE id=1",
                    [],
                    |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
                )
                .unwrap(),
            (0, 0)
        );
        assert!(
            destination
                .registered_graph_id("urn:test:metadata-only")
                .unwrap()
                .is_some()
        );
    }
}

#[test]
fn producer_roundtrip_carries_metadata_and_resumes_shared_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let key = key(&dir, "key");
    let source = Store::open_in_memory().unwrap();
    source.graph_create("urn:test:initial").unwrap();
    crate::store_stream::initialize(&source).unwrap();
    let mut spool = Vec::new();
    let signed = snapshot(&source, &key, &mut spool, 4 * 1024 * 1024).unwrap();
    let trust = admit(&signed, &key);
    assert!(trust.accepts(&signed.manifest, &signed.signature));
    let mut destination = Store::open_in_memory().unwrap();
    let mut applier = Applier::open(&destination).unwrap();
    applier.require_logical_store(trust.clone()).unwrap();
    crate::logical_io::bootstrap(
        &mut applier,
        &mut destination,
        &signed.manifest,
        &signed.signature,
        Cursor::new(&spool),
        signed.manifest.bytes,
    )
    .unwrap();
    let since = applier.logical_revision().unwrap();
    let fact_tx = source.latest_tx_id().unwrap();
    source.graph_create("urn:test:metadata-only").unwrap();
    assert_eq!(source.latest_tx_id().unwrap(), fact_tx);
    let mut wire = Vec::new();
    let through = revision(&source, &key, since, 100, MAX_LINE_BYTES, &mut wire).unwrap();
    assert!(through > since);
    assert!(matches!(
        crate::logical_io::revision(&mut applier, &mut destination, &mut Cursor::new(&wire))
            .unwrap(),
        Some(Outcome::Applied { .. })
    ));
    assert!(
        destination
            .registered_graph_id("urn:test:metadata-only")
            .unwrap()
            .is_some()
    );
    drop(applier);
    let mut reopened = Applier::open(&destination).unwrap();
    reopened.require_logical_store(trust).unwrap();
    assert_eq!(reopened.logical_revision(), Some(through));
    assert!(matches!(
        crate::logical_io::revision(&mut reopened, &mut destination, &mut Cursor::new(&wire))
            .unwrap(),
        Some(Outcome::Duplicate)
    ));
}

#[test]
fn producer_never_initializes_a_journal_or_returns_partial_cut() {
    let dir = tempfile::tempdir().unwrap();
    let key = key(&dir, "key");
    let source = Store::open_in_memory().unwrap();
    let mut output = Vec::new();
    assert!(snapshot(&source, &key, &mut output, 1024 * 1024).is_err());
    assert!(output.is_empty());
    assert!(revision(&source, &key, 0, 10, MAX_LINE_BYTES, &mut output).is_err());
    assert!(
        !source
            .conn
            .prepare("SELECT 1 FROM sqlite_schema WHERE name='store_replication_state'")
            .unwrap()
            .exists([])
            .unwrap()
    );
    crate::store_stream::initialize(&source).unwrap();
    assert!(snapshot(&source, &key, &mut output, 0).is_err());
    assert!(snapshot(&source, &key, &mut output, 1).is_err());
    assert!(output.is_empty());
}

#[test]
fn output_limits_refuse_before_any_revision_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let key = key(&dir, "key");
    let source = Store::open_in_memory().unwrap();
    crate::store_stream::initialize(&source).unwrap();
    source.graph_create("urn:test:after").unwrap();
    for (since, rows, bytes) in [
        (0, 0, MAX_LINE_BYTES),
        (0, 100_001, MAX_LINE_BYTES),
        (0, 10, 0),
        (0, 10, MAX_LINE_BYTES + 1),
        (0, 10, 1),
        (-1, 10, MAX_LINE_BYTES),
        (i64::MAX, 10, MAX_LINE_BYTES),
    ] {
        let mut output = Vec::new();
        assert!(revision(&source, &key, since, rows, bytes, &mut output).is_err());
        assert!(output.is_empty());
    }
    let mut output = Vec::new();
    revision(&source, &key, 0, 100, MAX_LINE_BYTES, &mut output).unwrap();
    let exact = output.len() as u64;
    let mut second = Vec::new();
    revision(&source, &key, 0, 100, exact, &mut second).unwrap();
    assert_eq!(second, output);
    second.clear();
    assert!(revision(&source, &key, 0, 100, exact - 1, &mut second).is_err());
    assert!(second.is_empty());
}

struct BrokenOutput {
    flush: bool,
}
impl Write for BrokenOutput {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.flush {
            Ok(bytes.len())
        } else {
            Err(std::io::Error::other("private transport detail"))
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Err(std::io::Error::other("private transport detail"))
    }
}

#[test]
fn write_or_flush_failure_returns_no_signed_receipt_or_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let key = key(&dir, "key");
    let source = Store::open_in_memory().unwrap();
    crate::store_stream::initialize(&source).unwrap();
    for flush in [false, true] {
        assert!(snapshot(&source, &key, &mut BrokenOutput { flush }, 1024 * 1024).is_err());
        let error = revision(
            &source,
            &key,
            0,
            100,
            MAX_LINE_BYTES,
            &mut BrokenOutput { flush },
        )
        .unwrap_err();
        assert!(!error.to_string().contains("private transport detail"));
    }
}

#[test]
fn returned_descriptor_cannot_enroll_a_wrong_key() {
    let dir = tempfile::tempdir().unwrap();
    let key = key(&dir, "key");
    let wrong = SigningIdentity::load(&dir.path().join("wrong"), "private fixture").unwrap();
    let source = Store::open_in_memory().unwrap();
    crate::store_stream::initialize(&source).unwrap();
    let mut spool = Vec::new();
    let signed = snapshot(&source, &key, &mut spool, 1024 * 1024).unwrap();
    assert!(!admit(&signed, &wrong).accepts(&signed.manifest, &signed.signature));
}
