//! Existing registry controls using only disposable synthetic stores.
use super::super::*;
use super::{fixture, state};

fn grant_count(store: &Store) -> i64 {
    store
        .conn
        .query_row("SELECT COUNT(*) FROM client_changeset_grants", [], |r| {
            r.get(0)
        })
        .unwrap()
}

fn registry_key(store: &mut Store, value: Option<&str>) {
    let e = store.lookup("urn:reg:synthetic").unwrap().unwrap();
    let a = store
        .lookup(&format!("{}publicKey", crate::namespace::DEFAULT_BASE_NS))
        .unwrap()
        .unwrap();
    if let Some(key) = value {
        store
            .conn
            .execute(
                "UPDATE facts SET v=?1 WHERE e=?2 AND a=?3",
                rusqlite::params![crate::Value::Str(key.into()).to_bytes(), e, a],
            )
            .unwrap();
    } else {
        store
            .conn
            .execute(
                "UPDATE facts SET valid_to='2026-01-02T00:00:00Z' WHERE e=?1 AND a=?2",
                rusqlite::params![e, a],
            )
            .unwrap();
    }
}

#[test]
fn issuance_requires_the_same_current_governed_root_registration() {
    for mutant in 0..7 {
        let mut store = Store::open_in_memory().unwrap();
        let (_, mut grant) = fixture(&mut store);
        let e = store.lookup(&grant.key_id).unwrap().unwrap();
        match mutant {
            0 => grant.key_id = "urn:reg:unregistered".into(),
            1 => grant.signer = "foreign-client".into(),
            2 => grant.public_key = "00".repeat(32),
            3 => {
                store
                    .conn
                    .execute("UPDATE facts SET g=42 WHERE e=?1", [e])
                    .unwrap();
            }
            4 => {
                let tier = store
                    .lookup(crate::governance::verifier_registry::TRUST_TIER)
                    .unwrap()
                    .unwrap();
                store
                    .conn
                    .execute("DELETE FROM facts WHERE e=?1 AND a=?2", [e, tier])
                    .unwrap();
            }
            5 => registry_key(&mut store, None),
            _ => {
                store
                    .conn
                    .execute(
                        "UPDATE facts SET valid_to='2099-01-01T00:00:00Z' WHERE e=?1",
                        [e],
                    )
                    .unwrap();
            }
        }
        let before = state(&store);
        let error = store.apply_client_write_grant(&grant).unwrap_err();
        assert!(
            error.to_string().contains("current exact governed key"),
            "{mutant}: {error}"
        );
        assert_eq!(grant_count(&store), 0);
        assert_eq!(state(&store), before);
    }
}

#[test]
fn registry_rotation_denies_old_grants_and_requires_a_new_exact_binding() {
    let mut store = Store::open_in_memory().unwrap();
    let (proposal, mut grant) = fixture(&mut store);
    store.apply_client_write_grant(&grant).unwrap();
    let next = ring::signature::Ed25519KeyPair::from_seed_unchecked(&[42; 32]).unwrap();
    let next_public = quipu_signing::public_key_hex(&next);
    registry_key(&mut store, Some(&next_public));
    let before = state(&store);
    assert!(admit(&mut store, &proposal).is_err());
    grant.revision += 1;
    assert!(store.apply_client_write_grant(&grant).is_err());
    assert_eq!(state(&store), before);
    grant.public_key = next_public;
    store.apply_client_write_grant(&grant).unwrap();
    let mut rotated = proposal;
    rotated.signature = quipu_signing::sign_hex(&next, &rotated.envelope.message().unwrap());
    // These raw fixture edits exercise the current registry reader, not the
    // separately governed registry amendment writer or historical base API.
    let key = grants::authorize(&store, &rotated, &rotated.changeset().unwrap()).unwrap();
    rotated.verify(&key).unwrap();
    assert_eq!(state(&store), before);
}

#[test]
fn registry_revocation_blocks_new_writes_but_not_local_grant_withdrawal() {
    let mut store = Store::open_in_memory().unwrap();
    let (proposal, mut grant) = fixture(&mut store);
    store.apply_client_write_grant(&grant).unwrap();
    registry_key(&mut store, None);
    let before = state(&store);
    assert!(admit(&mut store, &proposal).is_err());
    grant.revision += 1;
    assert!(store.apply_client_write_grant(&grant).is_err());
    grant.revoked = true;
    store.apply_client_write_grant(&grant).unwrap();
    assert!(admit(&mut store, &proposal).is_err());
    assert_eq!(state(&store), before);
}

#[test]
fn accepted_receipt_reconciliation_survives_registry_revocation() {
    let mut store = Store::open_in_memory().unwrap();
    let (proposal, grant) = fixture(&mut store);
    store.apply_client_write_grant(&grant).unwrap();
    let accepted = admit(&mut store, &proposal).unwrap();
    registry_key(&mut store, None);
    let before = state(&store);
    assert_eq!(admit(&mut store, &proposal).unwrap(), accepted);
    assert_eq!(state(&store), before);
    let mut fresh = proposal;
    fresh.envelope.operation_id = "00000000-0000-4000-8000-000000000002".into();
    let key = ring::signature::Ed25519KeyPair::from_seed_unchecked(&[41; 32]).unwrap();
    fresh.signature = quipu_signing::sign_hex(&key, &fresh.envelope.message().unwrap());
    assert!(admit(&mut store, &fresh).is_err());
    assert_eq!(state(&store), before);
}
