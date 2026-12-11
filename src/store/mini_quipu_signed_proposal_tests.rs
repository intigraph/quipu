//! aegis-2ndq.13 source slice: a mini whose home is not reachable through the
//! same-host owner path proposes its work as one signed changeset, and home
//! admits it through the existing s24.4 admission. FAKE key and synthetic
//! registry fixture only: no production key, grant, route or trust root.
use super::*;
use crate::client_changeset::master::{ClientWriteGrant, admit};
use crate::client_changeset::mini::{CarriedDeclarations, MiniProposal, attach, carried, propose};
use crate::client_changeset::{ProposalIdentity, SignedChangeSet};
use crate::store::graph_owner::mini_fork::member_journal;

const KEY_SEED: [u8; 32] = [41; 32];
const ISSUED: &str = "2026-03-02T00:00:00Z";

fn key() -> ring::signature::Ed25519KeyPair {
    ring::signature::Ed25519KeyPair::from_seed_unchecked(&KEY_SEED).unwrap()
}

fn identity(n: u8) -> ProposalIdentity {
    ProposalIdentity {
        key_id: "urn:reg:synthetic".into(),
        signer: "synthetic".into(),
        operation_id: format!("00000000-0000-4000-8000-0000000000{n:02}"),
        issued_at: ISSUED.into(),
        nonce: format!("{n:02}").repeat(16),
    }
}

/// Synthetic governed registration and an owner-issued ROOT grant on home.
fn enroll(home: &mut Store) {
    home.set_base_ns(crate::namespace::DEFAULT_BASE_NS);
    // A home transaction after the cut, so the synthetic registration rows
    // never change the frozen base the mini was materialized from.
    write_home(home, 0, &[a("urn:tick", MANY, "after-cut", TO)], TO);
    let public_key = quipu_signing::public_key_hex(&key());
    let ns = crate::namespace::DEFAULT_BASE_NS;
    let entity = home.intern("urn:reg:synthetic").unwrap();
    let class = home.intern(&format!("{ns}VerifierRegistration")).unwrap();
    for (predicate, value) in [
        (crate::namespace::RDF_TYPE.to_string(), Value::Ref(class)),
        (format!("{ns}verifier"), Value::Str("synthetic".into())),
        (format!("{ns}publicKey"), Value::Str(public_key.clone())),
        (format!("{ns}trustTier"), Value::Str("agent".into())),
    ] {
        let attribute = home.intern(&predicate).unwrap();
        home.conn
            .execute(
                "INSERT INTO facts(e,a,v,tx,valid_from,valid_to,op,g) \
                 VALUES(?1,?2,?3,?4,?5,NULL,1,0)",
                rusqlite::params![
                    entity,
                    attribute,
                    value.to_bytes(),
                    home.latest_tx_id().unwrap(),
                    T0
                ],
            )
            .unwrap();
    }
    let grant = ClientWriteGrant {
        id: "synthetic-remote-mini".into(),
        revision: 1,
        key_id: "urn:reg:synthetic".into(),
        signer: "synthetic".into(),
        public_key,
        store_id: home.store_id().unwrap(),
        log_epoch: home.log_epoch().unwrap(),
        graph: "ROOT".into(),
        predicates: [ONE.into(), MANY.into()].into(),
        valid_from: 0,
        valid_until: 4_102_444_800,
        revoked: false,
    };
    home.apply_client_write_grant(&grant).unwrap();
}

/// What home ships with the mini: the member journal at the mini's cut.
fn base(p: &Pair) -> crate::client_changeset::BaseJournal {
    member_journal(&p.home.legacy, p.mini.entry().base.local_tx, ROOT_GRAPH_IRI).unwrap()
}

fn footprint(home: &Store) -> (i64, i64) {
    (
        home.latest_tx_id().unwrap(),
        home.conn
            .query_row("SELECT COUNT(*) FROM client_changeset_receipts", [], |r| {
                r.get(0)
            })
            .unwrap(),
    )
}

fn current(home: &Store, s: &str, p: &str) -> Vec<String> {
    let e = home.lookup(s).unwrap().unwrap();
    let a = home.lookup(p).unwrap().unwrap();
    home.entity_facts_in_graph(e, 0)
        .unwrap()
        .into_iter()
        .filter(|f| f.attribute == a && f.valid_to.is_none())
        .map(|f| match f.value {
            Value::Str(v) => v,
            other => panic!("unexpected {other:?}"),
        })
        .collect()
}

fn signed(proposal: MiniProposal) -> SignedChangeSet {
    proposal.prepared.sign(&key()).unwrap()
}

#[test]
fn a_remote_mini_proposal_is_admitted_once_with_a_receipt_and_carries_a_scrubbed_writer() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (mut p, declared, bare) = fixture(dir.path());
    enroll(&mut p.home.legacy);
    let proposal = propose(&p.mini, base(&p), identity(1)).unwrap();

    // Carried: the writer's declarations without host and session, and the
    // manifest statement that they were removed.
    let c = &proposal.carried.clone();
    assert_eq!(c.declarations_scrubbed, ["host", "session"]);
    let writer = &c.transactions[&declared.to_string()];
    let mut expected = writer_map();
    expected.remove("host");
    expected.remove("session");
    assert_eq!(writer.declarations.as_ref(), Some(&expected));
    assert_eq!(writer.state, "observed");
    assert_eq!(c.transactions[&bare.to_string()].state, "unknown-no-row");
    let body = &proposal.prepared.body;
    for leaked in ["host-w", "session-w", "\"host\":", "\"session\":"] {
        assert!(!body.contains(leaked), "{leaked} left the mini: {body}");
    }
    assert!(body.contains("\"declarations_scrubbed\":[\"host\",\"session\"]"));

    // Home admits it once, with a receipt; the values land.
    let wire = signed(proposal);
    assert_eq!(carried(&wire).unwrap().as_ref(), Some(c));
    let receipt = admit(&mut p.home.legacy, &wire).unwrap();
    assert_eq!(receipt.operation_id, wire.envelope.operation_id);
    assert_eq!(current(&p.home.legacy, "urn:x", ONE), ["c"]);
    assert_eq!(current(&p.home.legacy, "urn:y", MANY), ["n"]);
    let after = footprint(&p.home.legacy);

    // A replay returns the original receipt and writes nothing.
    assert_eq!(admit(&mut p.home.legacy, &wire).unwrap(), receipt);
    assert_eq!(footprint(&p.home.legacy), after);

    // A changed payload under the same operation id refuses, writing nothing:
    // here only the carriage differs, which the signature still binds.
    let mut changed = propose(&p.mini, base(&p), identity(1)).unwrap();
    let mut other: CarriedDeclarations = changed.carried.clone();
    other
        .transactions
        .get_mut(&declared.to_string())
        .unwrap()
        .actor = Some("someone-else".into());
    changed.prepared = strip(changed.prepared);
    changed.prepared = attach(changed.prepared, &other).unwrap();
    let err = admit(&mut p.home.legacy, &signed(changed)).unwrap_err();
    assert!(err.to_string().contains("operation id reused"), "{err}");
    assert_eq!(footprint(&p.home.legacy), after);
}

/// Remove the carriage line again (a hand-built, still-canonical body).
fn strip(
    mut prepared: crate::client_changeset::PreparedChangeSet,
) -> crate::client_changeset::PreparedChangeSet {
    prepared.body = prepared
        .body
        .lines()
        .filter(|l| !l.starts_with("# carried-declarations:"))
        .map(|l| format!("{l}\n"))
        .collect();
    prepared
}

#[test]
fn unscrubbed_or_unstated_carriage_refuses_at_both_ends_and_home_writes_nothing() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (mut p, declared, _) = fixture(dir.path());
    enroll(&mut p.home.legacy);
    let before = footprint(&p.home.legacy);
    let proposal = propose(&p.mini, base(&p), identity(2)).unwrap();

    // The producer refuses to bind unscrubbed carriage.
    let mut leaky = proposal.carried.clone();
    leaky
        .transactions
        .get_mut(&declared.to_string())
        .unwrap()
        .declarations
        .as_mut()
        .unwrap()
        .insert("session".into(), "session-w".into());
    assert!(attach(strip(proposal.prepared.clone()), &leaky).is_err());

    // A hand-made body that carries host, or omits the statement, is signed
    // validly by the key yet refused by home before any authority or merge.
    for bad in [
        leaky,
        CarriedDeclarations {
            declarations_scrubbed: Vec::new(),
            ..proposal.carried.clone()
        },
    ] {
        let mut prepared = strip(proposal.prepared.clone());
        let json = serde_json::to_string(&bad).unwrap();
        let at = prepared.body.find("# digest: ").unwrap();
        prepared
            .body
            .insert_str(at, &format!("# carried-declarations: {json}\n"));
        prepared.envelope.body_sha256 = crate::client_changeset::digest(prepared.body.as_bytes());
        let wire = prepared.sign(&key()).unwrap();
        assert!(carried(&wire).is_err());
        assert!(admit(&mut p.home.legacy, &wire).is_err());
        assert_eq!(footprint(&p.home.legacy), before);
    }
}

#[test]
fn a_base_from_another_cut_or_lineage_refuses_before_preparing() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (mut p, _, _) = fixture(dir.path());
    // Home moves on; the journal at the new head is not this mini's base.
    write_home(&mut p.home.legacy, 0, &[a("urn:z", MANY, "home", TO)], TO);
    let later = member_journal(
        &p.home.legacy,
        p.home.legacy.latest_tx_id().unwrap(),
        ROOT_GRAPH_IRI,
    )
    .unwrap();
    let err = propose(&p.mini, later, identity(3)).unwrap_err();
    assert!(
        err.to_string().contains("not this mini's fork base"),
        "{err}"
    );
}
