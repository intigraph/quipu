//! A question stays signable until it is signed, withdrawn or expired, and is
//! signed exactly once. Synthetic keys and scratch stores only.
use super::*;

/// Open challenges one grant revision may have at a time.
const BOUND: usize = 16;

/// The reservation table as earlier versions created it: one row, so one
/// challenge, per grant revision.
const OLD_TABLE: &str = "CREATE TEMP TABLE keep AS SELECT * FROM attest_gateway_uses;
    DROP TABLE attest_gateway_uses;
    CREATE TABLE attest_gateway_uses (
      grant_id TEXT NOT NULL, revision INTEGER NOT NULL,
      nonce TEXT NOT NULL UNIQUE, consumed INTEGER NOT NULL DEFAULT 0,
      PRIMARY KEY(grant_id,revision));
    INSERT INTO attest_gateway_uses SELECT * FROM keep;
    DROP TABLE keep;";

pub(super) fn ask(store: &mut Store, proposal: &Proposal) -> Result<Challenge> {
    with_identity(Some(identity()), || store.attest_challenge(proposal))
}

pub(super) fn commit(
    store: &mut Store,
    auth: &Authenticator,
    c: &Challenge,
    count: u32,
) -> Result<Receipt> {
    let signed = sign(auth, c, count);
    with_identity(Some(identity()), || {
        store.attest_commit(&c.nonce, &signed.as_assertion())
    })
}

/// Let the challenge's own life time pass, as the stored bytes see it.
pub(super) fn expire(store: &Store, challenge: &Challenge) {
    let mut old = challenge.clone();
    old.expires_at = now().unwrap() - 1;
    let changed = store
        .conn
        .execute(
            "UPDATE attest_challenges SET data=?2 WHERE nonce=?1",
            params![old.nonce, encode(&old).unwrap()],
        )
        .unwrap();
    assert_eq!(changed, 1);
}

pub(super) fn count(store: &Store, sql: &str) -> i64 {
    store.conn.query_row(sql, [], |r| r.get(0)).unwrap()
}

pub(super) fn receipts(store: &Store) -> i64 {
    count(store, "SELECT COUNT(*) FROM attest_receipts")
}

fn file_store(root: &tempfile::TempDir) -> Store {
    let mut store = Store::open(root.path().join("store.db").to_str().unwrap()).unwrap();
    store.set_base_ns(DEFAULT_BASE_NS.to_string());
    store
}

#[test]
fn gateway_dismissed_prompt_then_sign() {
    let auth = Authenticator::es256();
    let (mut store, _, proposals) = pattern_fixture(&auth);
    let _dismissed = ask(&mut store, &proposals[0]).unwrap();
    let again = ask(&mut store, &proposals[0]).unwrap();
    commit(&mut store, &auth, &again, 1).unwrap();
    assert!(store.attest_verify_receipt(&again.nonce).unwrap());
    refused(ask(&mut store, &proposals[0]), "already signed");
    assert_eq!(receipts(&store), 1);
}

#[test]
fn gateway_expired_challenge_then_sign() {
    let auth = Authenticator::es256();
    let (mut store, _, proposals) = pattern_fixture(&auth);
    let late = ask(&mut store, &proposals[0]).unwrap();
    expire(&store, &late);
    refused(commit(&mut store, &auth, &late, 1), "expired challenge");
    let fresh = ask(&mut store, &proposals[0]).unwrap();
    // The expired one is removed with its reservation, and stays refused.
    assert_eq!(count(&store, "SELECT COUNT(*) FROM attest_challenges"), 1);
    assert_eq!(count(&store, "SELECT COUNT(*) FROM attest_gateway_uses"), 1);
    assert!(commit(&mut store, &auth, &late, 1).is_err());
    let ordinary = sign(&auth, &late, 1);
    assert!(
        store
            .attest_commit(&late.nonce, &ordinary.as_assertion())
            .is_err()
    );
    commit(&mut store, &auth, &fresh, 1).unwrap();
    assert_eq!(receipts(&store), 1);
}

#[test]
fn gateway_two_open_challenges_first_commit_wins() {
    for first in [0, 1] {
        let auth = Authenticator::es256();
        let (mut store, _, proposals) = pattern_fixture(&auth);
        // Two screens, and two different answers to the same question.
        let open = [
            ask(&mut store, &proposals[0]).unwrap(),
            ask(&mut store, &proposals[1]).unwrap(),
        ];
        // Neither can be committed on the ordinary path.
        for challenge in &open {
            let signed = sign(&auth, challenge, 1);
            assert!(
                store
                    .attest_commit(&challenge.nonce, &signed.as_assertion())
                    .is_err()
            );
        }
        commit(&mut store, &auth, &open[first], 1).unwrap();
        let landed = store.latest_tx_id().unwrap();
        refused(
            commit(&mut store, &auth, &open[1 - first], 2),
            "already signed",
        );
        assert!(commit(&mut store, &auth, &open[first], 2).is_err());
        assert_eq!(store.latest_tx_id().unwrap(), landed);
        assert_eq!(receipts(&store), 1);
        assert!(
            store
                .attest_receipt(&open[1 - first].nonce)
                .unwrap()
                .is_none()
        );
    }
}

#[cfg(unix)]
#[test]
fn gateway_race_of_two_commits_admits_one() {
    for _ in 0..8 {
        let auth = Authenticator::es256();
        let root = tempfile::tempdir().unwrap();
        let (mut store, _, proposals) = pattern_fixture_in(file_store(&root), &auth);
        let signed = [0, 1].map(|i| {
            let challenge = ask(&mut store, &proposals[i]).unwrap();
            let assertion = sign(&auth, &challenge, 1);
            (challenge.nonce, assertion)
        });
        let start = std::sync::Barrier::new(2);
        let won = std::thread::scope(|scope| {
            // Each commit has its own connection, so only the store decides.
            let workers = signed.each_ref().map(|(nonce, assertion)| {
                let mut own = file_store(&root);
                let start = &start;
                scope.spawn(move || {
                    start.wait();
                    with_identity(Some(identity()), || {
                        own.attest_commit(nonce, &assertion.as_assertion())
                    })
                    .is_ok()
                })
            });
            workers.map(|w| w.join().unwrap())
        });
        assert_eq!(won.iter().filter(|w| **w).count(), 1, "{won:?}");
        assert_eq!(receipts(&store), 1);
        assert_eq!(
            count(
                &store,
                "SELECT COUNT(*) FROM attest_gateway_uses WHERE consumed=1"
            ),
            1
        );
    }
}

#[test]
fn gateway_open_challenge_bound_is_reached_and_clears() {
    let auth = Authenticator::es256();
    let (mut store, grant, proposals) = pattern_fixture(&auth);
    let (second, other) = requests::second_request(&mut store, &grant, &proposals);
    store
        .attest_gateway_grant_apply(&second, Some(&other[0]))
        .unwrap();
    let open: Vec<_> = (0..BOUND)
        .map(|_| ask(&mut store, &proposals[0]).unwrap())
        .collect();
    let rows = count(&store, "SELECT COUNT(*) FROM attest_challenges");
    refused(
        ask(&mut store, &proposals[0]),
        "too many open challenges for this grant; retry in ",
    );
    assert_eq!(
        count(&store, "SELECT COUNT(*) FROM attest_challenges"),
        rows
    );
    // Another question is not held up by this one.
    ask(&mut store, &other[0]).unwrap();
    // Time alone frees a place, and the open ones stay valid.
    expire(&store, &open[3]);
    let fresh = ask(&mut store, &proposals[0]).unwrap();
    refused(ask(&mut store, &proposals[0]), "too many open challenges");
    for (_, challenge) in open.iter().enumerate().filter(|(i, _)| *i != 3) {
        expire(&store, challenge);
    }
    ask(&mut store, &proposals[0]).unwrap();
    assert_eq!(count(&store, "SELECT COUNT(*) FROM attest_challenges"), 3);
    commit(&mut store, &auth, &fresh, 1).unwrap();
}

#[test]
fn gateway_revoked_or_replaced_grant_refuses_every_open_challenge() {
    let auth = Authenticator::es256();
    let (mut store, mut grant, proposals) = pattern_fixture(&auth);
    let open = [
        ask(&mut store, &proposals[0]).unwrap(),
        ask(&mut store, &proposals[1]).unwrap(),
    ];
    grant.revision += 1;
    grant.revoked = true;
    store.attest_gateway_grant_apply(&grant, None).unwrap();
    for challenge in &open {
        assert!(commit(&mut store, &auth, challenge, 1).is_err());
    }
    assert!(ask(&mut store, &proposals[0]).is_err());
    // A higher active revision starts afresh; challenges of the old one do not.
    grant.revision += 1;
    grant.revoked = false;
    store
        .attest_gateway_grant_apply(&grant, Some(&proposals[0]))
        .unwrap();
    for challenge in &open {
        assert!(commit(&mut store, &auth, challenge, 1).is_err());
    }
    assert_eq!(receipts(&store), 0);
    let fresh = ask(&mut store, &proposals[0]).unwrap();
    commit(&mut store, &auth, &fresh, 1).unwrap();
}

#[test]
fn gateway_old_store_opens_and_keeps_its_meaning() {
    let auth = Authenticator::es256();
    let root = tempfile::tempdir().unwrap();
    let (mut store, grant, proposals) = pattern_fixture_in(file_store(&root), &auth);
    let (second, other) = requests::second_request(&mut store, &grant, &proposals);
    store
        .attest_gateway_grant_apply(&second, Some(&other[1]))
        .unwrap();
    let used = ask(&mut store, &proposals[0]).unwrap();
    commit(&mut store, &auth, &used, 1).unwrap();
    // Another alternative, as both questions share the answer of the first.
    let reserved = ask(&mut store, &other[1]).unwrap();
    store.conn.execute_batch(OLD_TABLE).unwrap();
    drop(store);

    // Opened twice: the change of the key happens once and loses no row.
    drop(file_store(&root));
    let mut store = file_store(&root);
    assert_eq!(count(&store, "SELECT COUNT(*) FROM attest_gateway_uses"), 2);
    // Committed stays used up.
    refused(ask(&mut store, &proposals[0]), "already signed");
    // Reserved and never committed is free again, and the challenge that was
    // on a screen during the change of version still counts.
    ask(&mut store, &other[1]).unwrap();
    commit(&mut store, &auth, &reserved, 2).unwrap();
    refused(ask(&mut store, &other[1]), "already signed");
    assert_eq!(receipts(&store), 2);
}

/// Layers are attached before the store's own tables are migrated. The old key
/// of a layer must not be read as this store's: the layer stays as it is, and
/// the store gets the new table, whether it had none or an old one.
#[test]
fn gateway_store_with_an_attached_old_layer_opens() {
    const LAYER: &str = "https://example.org/graph/layer";
    let keyed_by_grant = |store: &Store, schema: &str| {
        count(
            store,
            &format!(
                "SELECT COUNT(*) FROM pragma_table_info('attest_gateway_uses','{schema}')
                 WHERE name='grant_id' AND pk>0"
            ),
        ) == 1
    };
    for fresh in [true, false] {
        let auth = Authenticator::es256();
        let root = tempfile::tempdir().unwrap();
        let (source, layer) = (root.path().join("source.db"), root.path().join("layer.db"));
        let mut old = Store::open(source.to_str().unwrap()).unwrap();
        set(&mut old, LAYER, ITEM, STATUS, None, Value::Str("x".into()));
        drop(old);
        crate::store::respace::respace_file(&source, &layer, 7).unwrap();
        let raw = rusqlite::Connection::open(&layer).unwrap();
        raw.execute_batch(OLD_TABLE).unwrap();
        raw.execute(
            "INSERT INTO attest_gateway_uses VALUES('layer',1,'n',0)",
            [],
        )
        .unwrap();
        drop(raw);
        if !fresh {
            let store = file_store(&root);
            store.conn.execute_batch(OLD_TABLE).unwrap();
            assert!(keyed_by_grant(&store, "main"));
        }

        let mut store = Store::open_with_attachments(
            root.path().join("store.db").to_str().unwrap(),
            &[crate::store::attach::Attachment::read_only(
                "layer",
                layer.to_str().unwrap(),
            )],
        )
        .unwrap();
        store.set_base_ns(DEFAULT_BASE_NS.to_string());
        assert!(!keyed_by_grant(&store, "main"), "fresh={fresh}");
        assert!(keyed_by_grant(&store, "layer"), "fresh={fresh}");
        let rows = |schema: &str| format!("SELECT COUNT(*) FROM {schema}.attest_gateway_uses");
        assert_eq!(count(&store, &rows("main")), 0);
        assert_eq!(count(&store, &rows("layer")), 1);

        // The store's own table is the one that is used.
        let (mut store, _, proposals) = pattern_fixture_in(store, &auth);
        ask(&mut store, &proposals[0]).unwrap();
        let again = ask(&mut store, &proposals[0]).unwrap();
        commit(&mut store, &auth, &again, 1).unwrap();
        refused(ask(&mut store, &proposals[0]), "already signed");
        assert_eq!(count(&store, &rows("main")), 2);
        assert_eq!(count(&store, &rows("layer")), 1);
    }
}

/// The version before opens the changed store: the table and column names are
/// the same. These are its exact statements. It no longer refuses the second
/// challenge, but the store itself still refuses the second commit.
#[test]
fn gateway_statements_of_the_version_before_commit_once() {
    const RESERVE: &str =
        "INSERT INTO attest_gateway_uses(grant_id,revision,nonce,consumed) VALUES(?1,?2,?3,0)";
    const CONSUME: &str = "UPDATE attest_gateway_uses SET consumed=1 WHERE grant_id=?1 AND revision=?2 AND nonce=?3 AND consumed=0";
    let store = Store::open_in_memory_test_ns().unwrap();
    // Its own start-up statement leaves the changed table alone.
    store
        .conn
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS attest_gateway_uses (
               grant_id TEXT NOT NULL, revision INTEGER NOT NULL,
               nonce TEXT NOT NULL UNIQUE, consumed INTEGER NOT NULL DEFAULT 0,
               PRIMARY KEY(grant_id,revision));",
        )
        .unwrap();
    for nonce in ["a", "b"] {
        store.conn.execute(RESERVE, params!["g", 1, nonce]).unwrap();
    }
    assert!(store.conn.execute(RESERVE, params!["g", 2, "a"]).is_err());
    store.conn.execute(CONSUME, params!["g", 1, "a"]).unwrap();
    store.conn.execute(RESERVE, params!["g", 1, "c"]).unwrap();
    for nonce in ["b", "c"] {
        assert!(store.conn.execute(CONSUME, params!["g", 1, nonce]).is_err());
    }
    // Another revision of the same grant is its own use.
    store.conn.execute(RESERVE, params!["g", 2, "d"]).unwrap();
    store.conn.execute(CONSUME, params!["g", 2, "d"]).unwrap();
}
