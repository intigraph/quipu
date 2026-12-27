//! Disposable native barrier interleavings, never live grant writes.
use super::*;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

#[cfg(feature = "reactive-reasoner")]
struct Count(Arc<AtomicUsize>);
#[cfg(feature = "reactive-reasoner")]
impl crate::store::TransactObserver for Count {
    fn after_commit(&self, _: &mut Store, _: &crate::store::Delta) -> Result<()> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[test]
fn gateway_late_scope_change_rolls_back_every_effect_and_observer() {
    for at_commit in [false, true] {
        for change in 0..4 {
            let auth = Authenticator::es256();
            let (mut store, grant, proposals) = pattern_fixture(&auth);
            let count = Arc::new(AtomicUsize::new(0));
            #[cfg(feature = "reactive-reasoner")]
            store.add_observer(Arc::new(Count(count.clone())));
            let challenge = if at_commit {
                Some(
                    with_identity(Some(identity()), || store.attest_challenge(&proposals[0]))
                        .unwrap(),
                )
            } else {
                None
            };
            let mut changed = grant.clone();
            match change {
                0 => changed.revoked = true,
                1 => changed.revision += 1,
                2 => changed.valid_until = changed.valid_from,
                _ => changed.answer.generation = "f".repeat(64),
            }
            let payload = serde_json::to_string(&changed).unwrap().replace('\'', "''");
            let table = if at_commit {
                "attest_receipts"
            } else {
                "attest_challenges"
            };
            store.conn.execute_batch(&format!("CREATE TEMP TRIGGER revoke_late AFTER INSERT ON {table} BEGIN UPDATE attest_gateway_grants SET payload='{payload}' WHERE id='pattern-one-shot'; END;")).unwrap();
            let before = store.latest_tx_id().unwrap();
            let nonces: i64 = store
                .conn
                .query_row("SELECT COUNT(*) FROM attest_challenges", [], |r| r.get(0))
                .unwrap();
            let sign_count: i64 = store
                .conn
                .query_row(
                    "SELECT sign_count FROM attest_signers WHERE id=?1",
                    [ID],
                    |r| r.get(0),
                )
                .unwrap();
            let result = match challenge.as_ref() {
                Some(c) => with_identity(Some(identity()), || {
                    store.attest_commit(&c.nonce, &sign(&auth, c, 1).as_assertion())
                })
                .map(|_| ()),
                None => with_identity(Some(identity()), || store.attest_challenge(&proposals[0]))
                    .map(|_| ()),
            };
            assert!(result.is_err(), "late change {change}, commit {at_commit}");
            assert_eq!(store.latest_tx_id().unwrap(), before);
            assert_eq!(
                store.attest_gateway_grant_status(&grant.id).unwrap(),
                Some(grant)
            );
            assert_eq!(
                store
                    .conn
                    .query_row("SELECT COUNT(*) FROM attest_challenges", [], |r| r
                        .get::<_, i64>(0))
                    .unwrap(),
                nonces
            );
            assert_eq!(
                store
                    .conn
                    .query_row(
                        "SELECT sign_count FROM attest_signers WHERE id=?1",
                        [ID],
                        |r| r.get::<_, i64>(0)
                    )
                    .unwrap(),
                sign_count
            );
            assert_eq!(
                store
                    .conn
                    .query_row("SELECT COUNT(*) FROM attest_receipts", [], |r| r
                        .get::<_, i64>(0))
                    .unwrap(),
                0
            );
            assert_eq!(
                store
                    .conn
                    .query_row(
                        "SELECT COUNT(*) FROM attest_gateway_uses WHERE consumed=1",
                        [],
                        |r| r.get::<_, i64>(0)
                    )
                    .unwrap(),
                0
            );
            assert_eq!(count.load(Ordering::SeqCst), 0);
        }
    }
}

#[test]
fn gateway_concurrent_alternative_choices_each_get_a_challenge() {
    let auth = Authenticator::es256();
    let (store, _, proposals) = pattern_fixture(&auth);
    let store = Arc::new(Mutex::new(store));
    let start = Arc::new(std::sync::Barrier::new(3));
    let workers: Vec<_> = proposals
        .into_iter()
        .take(2)
        .map(|proposal| {
            let store = store.clone();
            let start = start.clone();
            std::thread::spawn(move || {
                start.wait();
                with_identity(Some(identity()), || {
                    store.lock().unwrap().attest_challenge(&proposal)
                })
                .is_ok()
            })
        })
        .collect();
    start.wait();
    assert_eq!(
        workers
            .into_iter()
            .filter_map(|w| w.join().ok())
            .filter(|b| *b)
            .count(),
        2
    );
    let store = store.lock().unwrap();
    assert_eq!(
        store
            .conn
            .query_row("SELECT COUNT(*) FROM attest_challenges", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        2
    );
    assert_eq!(
        store
            .conn
            .query_row("SELECT COUNT(*) FROM attest_gateway_uses", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        2
    );
}
