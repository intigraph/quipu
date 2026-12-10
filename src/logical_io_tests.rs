use super::*;
use crate::store_replica::{SnapshotTrust, manifest_hash, sign_revision, sign_snapshot};
use std::io::{BufReader, Cursor};

struct Fixture {
    source: Store,
    manifest: FullStoreManifest,
    spool: Vec<u8>,
    signature: String,
    trust: SnapshotTrust,
    key: crate::signing::SigningIdentity,
    _dir: tempfile::TempDir,
}

fn fixture() -> Fixture {
    let source = Store::open_in_memory().unwrap();
    source.graph_create("urn:test:before").unwrap();
    crate::store_stream::initialize(&source).unwrap();
    let mut spool = Vec::new();
    let receipt =
        crate::store_stream::write_snapshot(&source, &mut spool, 4 * 1024 * 1024).unwrap();
    let manifest =
        FullStoreManifest::new(receipt.header, receipt.sha256, receipt.rows, receipt.bytes);
    let dir = tempfile::tempdir().unwrap();
    let key = crate::signing::SigningIdentity::load(&dir.path().join("key"), "fixture").unwrap();
    let signature = sign_snapshot(&manifest, &key).unwrap();
    let trust = SnapshotTrust {
        public_key_hex: key.public_key_hex(),
        source: manifest.header.source.clone(),
        journal_generation: manifest.header.journal.generation.clone(),
        catalog_digest: manifest.header.journal.catalog_digest.clone(),
        manifest_sha256: manifest_hash(&manifest).unwrap(),
    };
    Fixture {
        source,
        manifest,
        spool,
        signature,
        trust,
        key,
        _dir: dir,
    }
}

fn receiver(f: &Fixture) -> (Store, Applier) {
    let store = Store::open_in_memory().unwrap();
    let mut applier = Applier::open(&store).unwrap();
    applier.require_logical_store(f.trust.clone()).unwrap();
    (store, applier)
}

fn apply(f: &Fixture, bytes: &[u8], cap: u64) -> (Store, Applier, Result<Outcome>) {
    let (mut store, mut applier) = receiver(f);
    // Small buffers exercise fragmentation, not just one in-memory line read.
    let reader = BufReader::with_capacity(7, Cursor::new(bytes));
    let result = bootstrap(
        &mut applier,
        &mut store,
        &f.manifest,
        &f.signature,
        reader,
        cap,
    );
    (store, applier, result)
}

#[test]
fn bounded_bootstrap_and_metadata_tail_use_shared_persisted_cursor() {
    let f = fixture();
    let (mut store, mut applier, result) = apply(&f, &f.spool, f.manifest.bytes);
    assert!(matches!(result.unwrap(), Outcome::Bootstrapped { .. }));
    assert!(
        store
            .registered_graph_id("urn:test:before")
            .unwrap()
            .is_some()
    );
    let since = applier.logical_revision().unwrap();
    f.source.graph_create("urn:test:later").unwrap();
    let tail = crate::store_stream::read_revision(&f.source, since, 100).unwrap();
    let frame = SignedRevision {
        signature: sign_revision(&tail, &f.key).unwrap(),
        revision: tail,
    };
    let mut encoded = serde_json::to_vec(&frame).unwrap();
    encoded.push(b'\n');
    let mut reader = BufReader::with_capacity(3, Cursor::new(&encoded));
    assert!(matches!(
        revision(&mut applier, &mut store, &mut reader).unwrap(),
        Some(Outcome::Applied { .. })
    ));
    assert!(
        store
            .registered_graph_id("urn:test:later")
            .unwrap()
            .is_some()
    );
    assert!(
        revision(&mut applier, &mut store, &mut reader)
            .unwrap()
            .is_none()
    );
    let progress = applier.logical_revision();
    drop(applier);
    let mut reopened = Applier::open(&store).unwrap();
    reopened.require_logical_store(f.trust.clone()).unwrap();
    assert_eq!(reopened.logical_revision(), progress);
    let mut replay = Cursor::new(&encoded);
    assert!(matches!(
        revision(&mut reopened, &mut store, &mut replay).unwrap(),
        Some(Outcome::Duplicate)
    ));
}

#[test]
fn partial_extra_and_corrupt_spools_preserve_destination_and_cursor() {
    let f = fixture();
    let mut extra = f.spool.clone();
    extra.extend_from_slice(b"{}\n");
    let mut corrupt = f.spool.clone();
    corrupt[1] ^= 1;
    for bytes in [&f.spool[..f.spool.len() - 1], &extra, &corrupt] {
        let (store, applier, result) = apply(&f, bytes, f.manifest.bytes);
        assert!(result.is_err());
        assert!(applier.progress().is_none());
        assert!(applier.logical_revision().is_none());
        assert!(
            store
                .registered_graph_id("urn:test:before")
                .unwrap()
                .is_none()
        );
    }
    for cap in [0, f.manifest.bytes - 1] {
        assert!(apply(&f, &f.spool, cap).2.is_err());
    }
}

#[test]
fn oversized_lines_are_bounded_and_unterminated_records_refuse() {
    for capacity in [1, 8192] {
        let mut reader = BufReader::with_capacity(
            capacity,
            Cursor::new(vec![b'x'; MAX_LINE_BYTES as usize + 4]),
        );
        assert!(read_line(&mut reader).is_err());
        assert_eq!(reader.stream_position().unwrap(), MAX_LINE_BYTES + 1);
    }
    assert!(read_line(&mut Cursor::new(b"{}")).is_err());
    assert!(read_line(&mut Cursor::new(b"")).unwrap().is_none());
}

#[test]
fn bad_signature_and_transport_failure_do_not_publish_bootstrap() {
    let mut f = fixture();
    f.signature = "00".repeat(64);
    let (_, applier, result) = apply(&f, &f.spool, f.manifest.bytes);
    assert!(result.is_err());
    assert!(applier.progress().is_none());
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("secret transport text"))
        }
    }
    let f = fixture();
    let (mut store, mut applier) = receiver(&f);
    let error = bootstrap(
        &mut applier,
        &mut store,
        &f.manifest,
        &f.signature,
        BufReader::new(Broken),
        f.manifest.bytes,
    )
    .unwrap_err();
    assert!(!error.to_string().contains("secret"));
    assert!(applier.progress().is_none());
}

#[test]
fn bad_tail_signature_or_truncation_preserves_bootstrap_cursor() {
    let f = fixture();
    let (mut store, mut applier, result) = apply(&f, &f.spool, f.manifest.bytes);
    result.unwrap();
    let before = applier.logical_revision();
    f.source.graph_create("urn:test:untrusted").unwrap();
    let tail = crate::store_stream::read_revision(&f.source, before.unwrap(), 100).unwrap();
    let mut bytes = serde_json::to_vec(&SignedRevision {
        revision: tail,
        signature: "00".repeat(64),
    })
    .unwrap();
    assert!(revision(&mut applier, &mut store, &mut Cursor::new(&bytes)).is_err());
    bytes.push(b'\n');
    assert!(revision(&mut applier, &mut store, &mut Cursor::new(&bytes)).is_err());
    assert_eq!(applier.logical_revision(), before);
    assert!(
        store
            .registered_graph_id("urn:test:untrusted")
            .unwrap()
            .is_none()
    );
}

use std::io::Seek;
