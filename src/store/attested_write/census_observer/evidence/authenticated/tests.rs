use super::*;
use crate::session_attestation::SessionBinding;
use ring::signature::{Ed25519KeyPair, KeyPair};

const NOW: u64 = 1_767_225_600;

struct Fixture {
    store: Store,
    binding: Binding,
    slots: Vec<Slot>,
    key: Ed25519KeyPair,
    registration: SessionBinding,
}

fn fixture() -> Fixture {
    let store = Store::open_in_memory().unwrap();
    let key = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
    let registration = SessionBinding::new(
        "fixture-principal",
        "fixture-shadow-session",
        hex::encode(key.public_key().as_ref()),
        "fixture-introducer",
        NOW - 1,
        NOW + 600,
    )
    .unwrap();
    store.attestation_register(&registration).unwrap();
    store
        .attestation_set_write(&registration.session, true)
        .unwrap();
    let mut binding = super::super::tests::binding();
    binding.scope.store = store.store_id().unwrap();
    binding.scope.epoch = store.log_epoch().unwrap();
    binding.scope.route = "attested-write".into();
    let slots = vec![super::super::tests::slot(&binding)];
    Fixture {
        store,
        binding,
        slots,
        key,
        registration,
    }
}

fn sign(f: &Fixture) -> AttestationEnvelope {
    let prepared = Prepared::bind(Some(&f.binding), &f.binding, &f.slots).unwrap();
    let body = hex::encode(prepared.signing_digest().unwrap());
    let mut envelope = AttestationEnvelope {
        version: attest::WRITE_V2.into(),
        key_id: f.registration.key_id.clone(),
        session: f.registration.session.clone(),
        introducer: f.registration.introducer.clone(),
        issued_at_epoch: NOW,
        nonce: "0123456789abcdef0123456789abcdef".into(),
        signature: String::new(),
        audience: Some(f.binding.scope.store.clone()),
    };
    envelope.signature = hex::encode(
        f.key
            .sign(&attest::canonical_message(
                &envelope,
                &payload(&body, &f.binding.scope.store),
            ))
            .as_ref(),
    );
    envelope
}

fn verify(f: &Fixture, e: &AttestationEnvelope) -> Result<Authenticated> {
    Authenticated::verify(&f.store, &f.binding, &f.binding, &f.slots, e, NOW)
}

#[test]
fn actual_registry_signature_and_owned_values_without_nonce_or_writer_mutation() {
    let mut f = fixture();
    let envelope = sign(&f);
    let head = f.store.latest_tx_id().unwrap();
    let proof = verify(&f, &envelope).unwrap();
    assert_eq!(
        proof.signer(),
        (
            f.registration.key_id.as_str(),
            f.registration.session.as_str()
        )
    );
    assert_eq!(proof.digest(), verify(&f, &envelope).unwrap().digest());
    f.slots[0].preimage.clear();
    f.slots[0].ontology.clear();
    let completed = proof
        .into_prepared()
        .finish(super::super::super::Completion::NativeRelease(8));
    assert_eq!(completed.slots[0].preimage, b"current");
    assert_eq!(completed.slots[0].ontology, "urn:fixture:ontology");
    assert_eq!(head, f.store.latest_tx_id().unwrap());
    assert!(
        !f.store
            .attestation_nonce_spent(&envelope.session, &envelope.nonce)
            .unwrap()
    );
    assert!(f.store.conn.is_autocommit());
    assert!(f.store.principal_chain().is_empty());
}

#[test]
fn changed_mapping_preimage_base_delta_and_profile_cannot_reuse_a_signature() {
    for field in 0..12 {
        let mut f = fixture();
        let envelope = sign(&f);
        match field {
            0 => f.slots[0].base.push(0),
            1 => f.slots[0].preimage.push(0),
            2 => f.slots[0].delta.push(0),
            3 => f.slots[0].class.push('x'),
            4 => f.slots[0].ontology.push('x'),
            5 => f.slots[0].bound = super::super::Bound::Known(Some(1)),
            6 => f.slots[0].entity.push('x'),
            7 => f.slots[0].predicate.push('x'),
            8 => f.binding.profile.generation += 1,
            9 => f.binding.profile.applicability[0] ^= 1,
            10 => f.binding.profile.digest[0] ^= 1,
            _ => f.binding.reservation[0] ^= 1,
        }
        // Keep declarations mutually consistent: equality alone would pass.
        f.slots[0].profile = f.binding.profile.clone();
        assert!(Prepared::bind(Some(&f.binding), &f.binding, &f.slots).is_ok());
        assert!(verify(&f, &envelope).is_err(), "field {field}");
    }
}

#[test]
fn even_valid_signature_cannot_change_route_lineage_or_registered_principal() {
    for field in 0..5 {
        let mut f = fixture();
        match field {
            0 => f.binding.scope.route = "*".into(),
            1 => f.binding.scope.store.push('x'),
            2 => f.binding.scope.epoch.push('x'),
            3 => f.binding.scope.principal = "declared-actor".into(),
            _ => f.binding.scope.route = "/episode".into(),
        }
        let envelope = sign(&f);
        assert!(verify(&f, &envelope).is_err(), "field {field}");
    }
}

#[test]
fn invalid_expired_revoked_unregistered_and_wrong_domain_proofs_refuse() {
    let f = fixture();
    let good = sign(&f);
    for field in 0..4 {
        let mut e = good.clone();
        match field {
            0 => e.signature = "00".repeat(64),
            1 => e.version = attest::WRITE_V1.into(),
            2 => e.audience = Some("other-store".into()),
            _ => e.session = "unregistered".into(),
        }
        assert!(verify(&f, &e).is_err());
    }
    assert!(
        Authenticated::verify(&f.store, &f.binding, &f.binding, &f.slots, &good, NOW + 601)
            .is_err()
    );
    f.store.attestation_revoke(&f.registration.session).unwrap();
    assert!(verify(&f, &good).is_err());
}

#[test]
fn signature_for_other_path_and_share_only_key_cannot_authenticate_evidence() {
    let f = fixture();
    let mut envelope = sign(&f);
    let prepared = Prepared::bind(Some(&f.binding), &f.binding, &f.slots).unwrap();
    let body = hex::encode(prepared.signing_digest().unwrap());
    let other = SignedBinding::Write(WriteBinding {
        method: "POST",
        path: "/episode",
        content_type: "application/json",
        body_sha256: &body,
        audience: Some(&f.binding.scope.store),
    });
    envelope.signature = hex::encode(
        f.key
            .sign(&attest::canonical_message(&envelope, &other))
            .as_ref(),
    );
    assert!(verify(&f, &envelope).is_err());
    let envelope = sign(&f);
    f.store
        .attestation_set_write(&f.registration.session, false)
        .unwrap();
    assert!(verify(&f, &envelope).is_err());
}

fn native_fixture() -> (Fixture, String, i64) {
    use crate::store::attested_write::tests as native;
    use crate::verdict_schemes::webauthn_tests::Authenticator;
    let auth = Authenticator::es256();
    let mut f = fixture();
    f.store = native::ready(&auth);
    f.store.attestation_register(&f.registration).unwrap();
    f.store
        .attestation_set_write(&f.registration.session, true)
        .unwrap();
    f.binding.scope.store = f.store.store_id().unwrap();
    f.binding.scope.epoch = f.store.log_epoch().unwrap();
    f.binding.scope.graph = native::OUT.into();
    f.slots[0].graph = native::OUT.into();
    f.slots[0].entity = native::SLOT.into();
    f.slots[0].predicate = native::SAID.into();
    let challenge = f
        .store
        .attest_challenge(&native::proposal("incoming"))
        .unwrap();
    f.slots[0].delta = serde_json::to_vec(&challenge.proposal.datums).unwrap();
    let signed = native::sign(&auth, &challenge, 8);
    let identity = crate::transaction_auth::Identity {
        principal: f.binding.scope.principal.clone(),
        credential_id: Some(f.registration.key_id.clone()),
        auth_class: "fixture-signed-request".into(),
        attestation: Default::default(),
    };
    crate::transaction_auth::with_identity(Some(identity), || {
        f.store
            .attest_commit(&challenge.nonce, &signed.as_assertion())
            .unwrap();
    });
    let (_, tx) = f.store.attest_receipt(&challenge.nonce).unwrap().unwrap();
    (f, challenge.nonce, tx.unwrap())
}

#[test]
fn actual_native_receipt_binds_authenticated_principal_and_key_not_declared_actor() {
    let (f, nonce, tx) = native_fixture();
    let (native, _) = f.store.attest_receipt(&nonce).unwrap().unwrap();
    assert_ne!(native.challenge.actor, f.binding.scope.principal);
    let proof = verify(&f, &sign(&f)).unwrap();
    let digest = proof.digest();
    let before = f.store.conn.total_changes();
    let bound = proof.bind_native_receipt(&f.store, &nonce, tx).unwrap();
    assert_eq!(bound.receipt(), (nonce.as_str(), tx));
    assert_eq!(bound.digest(), digest);
    assert_eq!(f.store.conn.total_changes(), before);
    assert!(f.store.conn.is_autocommit());
}

#[test]
fn signed_declaration_cannot_substitute_for_native_route_proof() {
    for field in 0..10 {
        let (mut f, mut nonce, mut tx) = native_fixture();
        match field {
            0 => tx = 0,
            1 => tx += 1,
            2 => nonce = "00".repeat(32),
            3 => f.slots[0].entity.push('x'),
            4 => {
                f.binding.scope.graph = "urn:other-graph".into();
                f.slots[0].graph = f.binding.scope.graph.clone();
            }
            5 => {
                f.store
                    .conn
                    .execute(
                        "UPDATE transaction_auth SET principal='declared-actor' WHERE tx=?1",
                        [tx],
                    )
                    .unwrap();
            }
            6 => {
                f.store
                    .conn
                    .execute(
                        "UPDATE transaction_auth SET credential_id='other-key' WHERE tx=?1",
                        [tx],
                    )
                    .unwrap();
            }
            7 => {
                let (mut receipt, _) = f.store.attest_receipt(&nonce).unwrap().unwrap();
                receipt.signature[0] ^= 1;
                f.store
                    .conn
                    .execute(
                        "UPDATE attest_receipts SET data=?1 WHERE nonce=?2",
                        rusqlite::params![serde_json::to_vec(&receipt).unwrap(), nonce],
                    )
                    .unwrap();
            }
            8 => {
                f.store
                    .conn
                    .execute(
                        "UPDATE attest_receipts SET tx=NULL WHERE nonce=?1",
                        [&nonce],
                    )
                    .unwrap();
            }
            _ => f.slots[0].delta.push(0),
        }
        let proof = verify(&f, &sign(&f)).unwrap();
        assert!(
            proof.bind_native_receipt(&f.store, &nonce, tx).is_err(),
            "field {field}"
        );
        assert!(f.store.conn.is_autocommit());
    }
}

#[cfg(all(feature = "shacl", target_os = "linux"))]
#[path = "tests/native_reads.rs"]
mod native_reads;
