//! A mini whose home is not reachable through the
//! same-host owner path proposes its work as one signed changeset, and home
//! admits it through the existing admission. FAKE key and synthetic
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
    enroll_graph(home, "ROOT", &[ONE, MANY]);
}

/// Synthetic governed registration and an owner-issued grant for `graph`.
fn enroll_graph(home: &mut Store, graph: &str, predicates: &[&str]) {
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
        id: format!("synthetic-remote-mini:{graph}"),
        revision: 1,
        key_id: "urn:reg:synthetic".into(),
        signer: "synthetic".into(),
        public_key,
        store_id: home.store_id().unwrap(),
        log_epoch: home.log_epoch().unwrap(),
        graph: graph.into(),
        predicates: predicates.iter().map(|p| (*p).to_owned()).collect(),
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
    current_in(home, 0, s, p)
}

fn current_in(home: &Store, g: i64, s: &str, p: &str) -> Vec<String> {
    let Some(e) = home.lookup(s).unwrap() else {
        return Vec::new();
    };
    let a = home.lookup(p).unwrap().unwrap();
    home.entity_facts_in_graph(e, g)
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

/// A mini whose one writable member is a named home graph.
/// Home holds x=a in that graph at the cut. The mini changes x to c
/// under a fully declared writer.
fn named_pair(dir: &std::path::Path) -> (Pair, i64) {
    use crate::store::graph_owner::mini_fork::tests::LEG;
    let mut home = crate::store::graph_owner::mini_fork::tests::home();
    home.legacy
        .ownership_operation(|s| s.load_shapes("home-shapes", SHAPES, FROM))
        .unwrap();
    let g = home.legacy.committed_graph_id(LEG).unwrap().unwrap();
    write_home(&mut home.legacy, g, &[a("urn:x", ONE, "a", T0)], T0);
    let cut = home.legacy.latest_tx_id().unwrap();
    let fork = home
        .legacy
        .ownership_operation(|s| s.fork_create("same", cut, T0, None))
        .unwrap();
    let path = dir.join("mini.db");
    let spec = MaterializeSpec {
        base_row_budget: 10_000,
        name: "agent-n".into(),
        members: vec![MiniForkMember {
            iri: LEG.into(),
            role: MemberRole::Writable,
        }],
        created_at: FROM.into(),
    };
    let mut mini = materialize_on_legacy(&home.catalog, &mut home.legacy, &spec, &path).unwrap();
    let d = datums(
        mini.store(),
        &[r("urn:x", ONE, "a"), a("urn:x", ONE, "c", TT)],
    );
    as_request(WRITER, "urn:crew:mini-writer", || {
        mini.transact(LEG, &d, TT, Some("writer"))
    })
    .unwrap();
    (
        Pair {
            home,
            mini,
            path,
            fork,
        },
        g,
    )
}

#[test]
fn a_named_graph_proposal_is_admitted_only_under_a_grant_for_that_exact_graph() {
    use crate::store::graph_owner::mini_fork::tests::LEG;
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (mut p, g) = named_pair(dir.path());
    let base = member_journal(&p.home.legacy, p.mini.entry().base.local_tx, LEG).unwrap();
    assert_eq!(base.graph(), LEG);
    let wire = signed(propose(&p.mini, base, identity(4)).unwrap());
    assert_eq!(wire.envelope.graph, LEG);

    // A ROOT grant does not reach a named graph: refused, nothing written.
    enroll(&mut p.home.legacy);
    let before = footprint(&p.home.legacy);
    assert!(admit(&mut p.home.legacy, &wire).is_err());
    assert_eq!(footprint(&p.home.legacy), before);

    // The ROOT graph's IRI spelling is not a second name for ROOT.
    let mut alias = ClientWriteGrant {
        id: "alias".into(),
        revision: 1,
        key_id: "urn:reg:synthetic".into(),
        signer: "synthetic".into(),
        public_key: quipu_signing::public_key_hex(&key()),
        store_id: p.home.legacy.store_id().unwrap(),
        log_epoch: p.home.legacy.log_epoch().unwrap(),
        graph: ROOT_GRAPH_IRI.into(),
        predicates: [ONE.to_owned()].into(),
        valid_from: 0,
        valid_until: 4_102_444_800,
        revoked: false,
    };
    assert!(p.home.legacy.apply_client_write_grant(&alias).is_err());
    alias.graph = "urn:other-graph".into();
    alias.id = "other".into();
    p.home.legacy.apply_client_write_grant(&alias).unwrap();
    assert!(admit(&mut p.home.legacy, &wire).is_err());
    assert_eq!(footprint(&p.home.legacy), before);

    // A grant naming exactly this graph admits it, into this graph only.
    enroll_graph(&mut p.home.legacy, LEG, &[ONE]);
    let receipt = admit(&mut p.home.legacy, &wire).unwrap();
    assert_eq!(current_in(&p.home.legacy, g, "urn:x", ONE), ["c"]);
    assert!(current(&p.home.legacy, "urn:x", ONE).is_empty());
    let after = footprint(&p.home.legacy);
    assert_eq!(admit(&mut p.home.legacy, &wire).unwrap(), receipt);
    assert_eq!(footprint(&p.home.legacy), after);
}

use crate::client_changeset::master::promotion::{
    Action, Archives, Outcome, Request, promote, reconcile,
};
use crate::store::graph_owner::mini_fork::tests::LEG;

fn authenticated<T>(f: impl FnOnce() -> T) -> T {
    crate::transaction_auth::with_identity(
        Some(crate::transaction_auth::Identity {
            principal: "synthetic".into(),
            credential_id: Some("credential".into()),
            auth_class: "named_bearer".into(),
            attestation: Default::default(),
        }),
        f,
    )
}

#[test]
fn promotion_reconciles_lost_acceptance_and_verifies_exact_archive_rows() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (mut p, g) = named_pair(dir.path());
    let home = &mut p.home.legacy;
    let base = member_journal(home, p.mini.entry().base.local_tx, LEG).unwrap();
    let proposal = signed(propose(&p.mini, base, identity(5)).unwrap());
    let mut request = Request {
        proposal: proposal.clone(),
        action: Action::Lookup,
    };
    let archives = Archives::from([("synthetic".into(), LEG.into())]);
    assert!(authenticated(|| promote(home, &archives, &request)).is_err());
    enroll_graph(home, LEG, &[ONE]);
    assert!(promote(home, &archives, &request).is_err());
    assert!(authenticated(|| promote(home, &Archives::new(), &request)).is_err());
    let mut wrong = request.clone();
    wrong.proposal.envelope.fork_id = "urn:quipu:mini:other".into();
    wrong.proposal.signature =
        quipu_signing::sign_hex(&key(), &wrong.proposal.envelope.message().unwrap());
    assert!(authenticated(|| promote(home, &archives, &wrong)).is_err());
    let mut calls = vec![];
    let result = authenticated(|| {
        reconcile(&proposal, |action| {
            calls.push(action);
            request.action = action;
            let outcome = promote(home, &archives, &request)?;
            if action == Action::Apply {
                return Err(crate::Error::Store("lost reply".into()));
            }
            Ok(outcome)
        })
    })
    .unwrap();
    assert_eq!(calls, [Action::Lookup, Action::Apply, Action::Lookup]);
    assert_eq!(current_in(home, g, "urn:x", ONE), ["c"]);
    assert!(current(home, "urn:x", ONE).is_empty());
    let before = footprint(home);
    let replay = authenticated(|| {
        reconcile(&proposal, |action| {
            assert_eq!(action, Action::Lookup);
            promote(home, &archives, &request)
        })
    })
    .unwrap();
    assert_eq!(result, replay);
    assert_eq!(footprint(home), before);
    let mut wrong_rows = result;
    if let Outcome::Accepted {
        inserted, deleted, ..
    } = &mut wrong_rows
    {
        assert_eq!(inserted.len(), 1);
        assert_eq!(deleted.len(), 1);
        inserted.clear();
    }
    assert!(wrong_rows.verify(&proposal).is_err());
    let mut bad = replay;
    if let Outcome::Accepted { receipt, .. } = &mut bad {
        receipt.operation_id.clear();
    }
    assert!(bad.verify(&proposal).is_err());
    let mut calls = 0;
    assert!(
        reconcile(&proposal, |_| {
            calls += 1;
            Err(crate::Error::Store("lookup unavailable".into()))
        })
        .is_err()
    );
    assert_eq!(calls, 1);
    home.conn.execute(
        "UPDATE client_changeset_receipts SET receipt=json_set(receipt, '$.post_state_hash', ?1)",
        [crate::client_changeset::digest(b"wrong state")],
    ).unwrap();
    assert!(authenticated(|| promote(home, &archives, &request)).is_err());
    assert_eq!(footprint(home), before);
}

#[test]
fn promotion_conflict_holds_even_clean_slots_and_creates_no_receipt() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (mut p, g) = named_pair(dir.path());
    let d = datums(p.mini.store(), &[a("urn:y", MANY, "clean", TT)]);
    p.mini.transact(LEG, &d, TT, Some("writer")).unwrap();
    let home = &mut p.home.legacy;
    let base = member_journal(home, p.mini.entry().base.local_tx, LEG).unwrap();
    let proposal = signed(propose(&p.mini, base, identity(6)).unwrap());
    enroll_graph(home, LEG, &[ONE, MANY]);
    write_home(
        home,
        g,
        &[r("urn:x", ONE, "a"), a("urn:x", ONE, "b", TO)],
        TO,
    );
    let before = footprint(home);
    let archives = Archives::from([("synthetic".into(), LEG.into())]);
    let request = Request {
        proposal,
        action: Action::Apply,
    };
    let Outcome::Conflict { rows } = authenticated(|| promote(home, &archives, &request)).unwrap()
    else {
        panic!("expected conflict")
    };
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].predicate, ONE);
    assert_eq!(rows[0].base, ["\"a\""]);
    assert_eq!(rows[0].ours, ["\"b\""]);
    assert_eq!(rows[0].theirs, ["\"c\""]);
    assert_eq!(footprint(home), before);
    assert!(current_in(home, g, "urn:y", MANY).is_empty());
}

#[test]
fn promotion_refuses_root_even_with_an_exact_grant_and_archive_mapping() {
    let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
    let (mut p, _, _) = fixture(dir.path());
    enroll(&mut p.home.legacy);
    let proposal = signed(propose(&p.mini, base(&p), identity(7)).unwrap());
    let request = Request {
        proposal,
        action: Action::Apply,
    };
    let before = footprint(&p.home.legacy);
    let archives = Archives::from([("synthetic".into(), "ROOT".into())]);
    assert!(authenticated(|| promote(&mut p.home.legacy, &archives, &request)).is_err());
    assert_eq!(footprint(&p.home.legacy), before);
}

#[test]
fn archive_retirement_rejects_mismatch_and_persists_across_restart() {
    use crate::store::graph_owner::mini_fork::retire::{self, promotion::*};
    for stale in [false, true] {
        let dir = crate::store::graph_owner::mini_fork::tests::private_dir();
        let (mut p, _) = named_pair(dir.path());
        let home = &mut p.home.legacy;
        let base = member_journal(home, p.mini.entry().base.local_tx, LEG).unwrap();
        let proposal = signed(propose(&p.mini, base, identity(8)).unwrap());
        enroll_graph(home, LEG, &[ONE]);
        let archives = Archives::from([("synthetic".into(), LEG.into())]);
        let mut request = Request {
            proposal: proposal.clone(),
            action: Action::Apply,
        };
        let result = authenticated(|| promote(home, &archives, &request)).unwrap();
        request.action = Action::Lookup;
        let public = quipu_signing::public_key_hex(&key());
        for (signer, graph) in [("other", LEG), ("synthetic", "urn:other")] {
            assert!(
                Confirmed::lookup(proposal.clone(), signer, &public, graph, |_| panic!()).is_err()
            );
        }
        let mut wrong = authenticated(|| promote(home, &archives, &request)).unwrap();
        if let Outcome::Accepted { receipt, .. } = &mut wrong {
            receipt.operation_id.clear();
        }
        assert!(
            Confirmed::lookup(proposal.clone(), "synthetic", &public, LEG, |_| Ok(wrong)).is_err()
        );
        let confirmed = Confirmed::lookup(proposal, "synthetic", &public, LEG, |_| {
            authenticated(|| promote(home, &archives, &request))
        })
        .unwrap();
        assert_eq!(confirmed.outcome(), &result);
        if stale {
            let d = datums(p.mini.store(), &[a("urn:y", MANY, "later", TT)]);
            p.mini.transact(LEG, &d, TT, Some("writer")).unwrap();
        }
        let entry = p.mini.entry().clone();
        drop(p.mini);
        let before = footprint(home);
        let retire =
            |home: &mut Store| retire_cold_on_legacy(home, &p.path, &entry.name, TT, &confirmed);
        if stale {
            assert!(retire(home).is_err());
            assert!(retire::retirement(home, &entry.name).unwrap().is_none());
            let mini = MiniQuipu::open_read_only(&p.path, &entry).unwrap();
            assert!(retire::fenced(mini.store()).unwrap().is_none());
            continue;
        }
        // Interrupt the registry transaction after the mini fence commits.
        home.conn
            .execute_batch(
                "CREATE TEMP TRIGGER interrupt_retire BEFORE UPDATE ON mini_quipu_forks
            BEGIN SELECT RAISE(ABORT, 'simulated interruption'); END;",
            )
            .unwrap();
        assert!(retire(home).is_err());
        assert!(receipt(home, &entry.name).unwrap().is_none());
        let mini = MiniQuipu::open_read_only(&p.path, &entry).unwrap();
        assert!(retire::fenced(mini.store()).unwrap().is_some());
        drop(mini);
        home.conn
            .execute_batch("DROP TRIGGER interrupt_retire")
            .unwrap();
        let recorded = retire(home).unwrap();
        assert_eq!(recorded.last_merge, "promoted");
        assert_eq!(footprint(home), before);
        drop(p.home.legacy);
        let mut reopened =
            Store::open(p.home._dir.path().join("legacy.db").to_str().unwrap()).unwrap();
        assert_eq!(receipt(&reopened, &entry.name).unwrap(), Some(result));
        assert_eq!(retire(&mut reopened).unwrap(), recorded);
        assert_eq!(footprint(&reopened), before);
        assert!(
            retire::verify_receipts(&reopened, &entry.name)
                .unwrap()
                .is_empty()
        );
        assert!(
            reopened
                .conn
                .execute("DELETE FROM mini_quipu_promotions", [])
                .is_err()
        );
    }
}
