//! Bounded nonce retention on writable primaries only.
use super::super::SharedStore;

// The nonce primary key scatters expired rows across many SQLite pages.
// Return the fair writer mutex between transactions so a queued request
// waits for at most one chunk of this pass, even on a cold index.
const ROWS_PER_HOLD: usize = 32;

fn prune_pass(store: &SharedStore, batch: usize, now: u64) -> quipu::Result<usize> {
    let budget = batch.min(2_000);
    let mut total = 0;
    while total < budget {
        let limit = ROWS_PER_HOLD.min(budget - total);
        let removed = store.lock().attestation_prune_nonces_batch(
            now,
            quipu::session_attestation::ATTESTATION_SKEW_SECS,
            limit,
        )?;
        total += removed;
        if removed < limit {
            break;
        }
    }
    // Signed reads spend into their own file; pruning it never takes the writer.
    if let Some(ledger) = &store.read_nonces {
        total += ledger.prune(
            now,
            quipu::session_attestation::ATTESTATION_SKEW_SECS,
            budget,
        )?;
    }
    Ok(total)
}

pub(super) fn spawn(store: &SharedStore, batch: usize) -> Option<tokio::task::JoinHandle<()>> {
    if batch == 0 {
        return None;
    }
    let store = store.clone();
    Some(tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(60));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            let store = store.clone();
            let result = tokio::task::spawn_blocking(move || {
                prune_pass(&store, batch, quipu::time::epoch_secs())
            })
            .await;
            match result {
                Ok(Ok(0)) => {}
                Ok(Ok(n)) => eprintln!("attestation: pruned {n} expired nonce(s)"),
                Ok(Err(e)) => eprintln!("attestation: nonce prune failed: {e}"),
                Err(e) => {
                    eprintln!("attestation: nonce prune worker stopped: {e}");
                    return;
                }
            }
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use quipu::session_attestation::AttestationBindings;

    fn fixture() -> SharedStore {
        let store = quipu::Store::open_in_memory().unwrap();
        for nonce in ["old-a", "old-b"] {
            store.consume_nonce("example-session", nonce, 1).unwrap();
        }
        std::sync::Arc::new(crate::StoreHandle::writer_only(store))
    }

    #[test]
    fn a_pass_spans_multiple_holds_without_exceeding_its_budget() {
        let store = fixture();
        let now = quipu::time::epoch_secs();
        {
            let writer = store.lock();
            for i in 0..ROWS_PER_HOLD {
                writer
                    .consume_nonce("example-session", &format!("old-{i}"), 1)
                    .unwrap();
            }
            writer
                .consume_nonce("example-session", "fresh", now)
                .unwrap();
        }
        let budget = ROWS_PER_HOLD + 1;
        assert_eq!(prune_pass(&store, budget, now).unwrap(), budget);
        assert_eq!(prune_pass(&store, budget, now).unwrap(), 1);
        assert!(
            store
                .lock()
                .attestation_nonce_spent("example-session", "fresh")
                .unwrap()
        );
    }

    #[test]
    fn disabled_worker_never_spawns() {
        let store = fixture();
        assert!(spawn(&store, 0).is_none());
        assert!(
            store
                .lock()
                .attestation_nonce_spent("example-session", "old-a")
                .unwrap()
        );
    }

    #[tokio::test]
    async fn scheduled_first_pass_is_bounded() {
        let store = fixture();
        let task = spawn(&store, 1).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let guard = store.lock();
                let remaining = ["old-a", "old-b"]
                    .into_iter()
                    .filter(|nonce| {
                        guard
                            .attestation_nonce_spent("example-session", nonce)
                            .unwrap()
                    })
                    .count();
                drop(guard);
                if remaining == 1 {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        task.abort();
    }
}
