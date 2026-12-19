use super::ReadNonceLedger;

#[test]
fn a_spend_is_refused_twice_and_survives_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let path = ReadNonceLedger::path_for(dir.path().join("store.db").to_str().unwrap());
    let ledger = ReadNonceLedger::open(&path).unwrap();
    assert!(ledger.consume("s", "n", 100).unwrap());
    assert!(!ledger.consume("s", "n", 100).unwrap());
    assert!(ledger.consume("other", "n", 100).unwrap());
    drop(ledger);
    let reopened = ReadNonceLedger::open(&path).unwrap();
    assert!(reopened.spent("s", "n").unwrap());
    assert!(!reopened.consume("s", "n", 100).unwrap());
}

#[test]
fn pruning_removes_only_spends_past_the_replay_horizon() {
    let ledger = ReadNonceLedger::open_in_memory().unwrap();
    let now = 1_000_000;
    ledger.consume("s", "old", 1).unwrap();
    ledger.consume("s", "fresh", now).unwrap();
    assert_eq!(ledger.prune(now, 300, 10).unwrap(), 1);
    assert!(!ledger.spent("s", "old").unwrap());
    assert!(ledger.spent("s", "fresh").unwrap());
}

/// The point of the ledger: a graph write transaction held open on the store
/// does not delay a signed read's spend, and the binding is still re-read.
#[test]
fn a_read_settles_while_the_graph_writer_holds_a_write_transaction() {
    use crate::session_attestation::SessionBinding;
    use crate::transaction_auth::{AttestState, PendingAttestation};

    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("store.db");
    let db = db.to_str().unwrap();
    let writer = crate::Store::open(db).unwrap();
    let now = crate::time::epoch_secs();
    let mut binding = SessionBinding::new(
        "urn:fixture:reader",
        "ledger-session",
        "ab".repeat(32),
        "urn:fixture:introducer",
        now - 10,
        now + 3600,
    )
    .unwrap();
    binding.allow_write = true;
    writer.attestation_register(&binding).unwrap();
    let reader = crate::Store::open_read_only(db).unwrap();
    let ledger = ReadNonceLedger::open(&ReadNonceLedger::path_for(db)).unwrap();

    writer.conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    writer
        .conn
        .execute(
            "INSERT INTO attestation_nonces VALUES ('held', 'held', 1)",
            [],
        )
        .unwrap();
    let pending = |nonce: &str| {
        PendingAttestation::new(
            binding.session.clone(),
            nonce.to_owned(),
            binding.key_id.clone(),
            binding.introducer.clone(),
        )
    };
    let first = pending("n1");
    let started = std::time::Instant::now();
    reader.recheck_read_binding(&first).unwrap();
    ledger.settle(&first).unwrap();
    assert!(started.elapsed() < std::time::Duration::from_secs(1));
    assert_eq!(first.state(), AttestState::Spent);
    let replay = pending("n1");
    reader.recheck_read_binding(&replay).unwrap();
    assert!(ledger.settle(&replay).is_err());
    assert!(matches!(
        replay.state(),
        AttestState::Refused {
            verdict: "replay",
            ..
        }
    ));
    writer.conn.execute_batch("COMMIT").unwrap();

    // A revocation committed by the writer is honoured by the next read.
    writer.attestation_revoke(&binding.session).unwrap();
    let revoked = pending("n2");
    assert!(reader.recheck_read_binding(&revoked).is_err());
    assert!(ledger.settle(&revoked).is_err());
    assert!(matches!(
        revoked.state(),
        AttestState::Refused {
            verdict: "revoked",
            ..
        }
    ));
    assert!(!ledger.spent(&binding.session, "n2").unwrap());
}
