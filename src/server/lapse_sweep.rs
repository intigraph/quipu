//! Time-expiry sweep on writable primaries only (`src/store/lapse.rs`).
use super::super::SharedStore;

/// How often passed `quipu:expiresAt` deadlines are turned into events.
const TICK_SECS: u64 = 60;
/// Events appended per pass at most; the rest wait for the next tick.
const MAX_PER_PASS: usize = 500;

pub(super) fn spawn(store: &SharedStore) -> tokio::task::JoinHandle<()> {
    let store = store.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(TICK_SECS));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // A bad value stays unparseable until a writer replaces it, so its
        // count is logged when it changes, not on every pass.
        let mut last_unparseable = 0;
        loop {
            tick.tick().await;
            let store = store.clone();
            let result = tokio::task::spawn_blocking(move || {
                store
                    .lock()
                    .emit_lapses(&quipu::time::now_iso(), MAX_PER_PASS)
            })
            .await;
            match result {
                Ok(Ok(s)) => {
                    if s.emitted > 0 || s.unparseable != last_unparseable {
                        eprintln!(
                            "lapse: emitted {} entity.lapsed event(s); {} unparseable expiresAt value(s)",
                            s.emitted, s.unparseable
                        );
                    }
                    last_unparseable = s.unparseable;
                }
                Ok(Err(e)) => eprintln!("lapse: sweep failed: {e}"),
                Err(e) => {
                    eprintln!("lapse: sweep worker stopped: {e}");
                    return;
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store_with_passed_deadline() -> SharedStore {
        let mut store = quipu::Store::open_in_memory().unwrap();
        let datum = quipu::store::Datum {
            entity: store.intern("http://example.org/pr/1").unwrap(),
            attribute: store.intern(quipu::store::lapse::EXPIRES_AT).unwrap(),
            value: quipu::Value::Str("2020-01-01T00:00:00Z".into()),
            valid_from: "2019-12-30T00:00:00Z".into(),
            valid_to: None,
            op: quipu::Op::Assert,
        };
        store
            .transact(&[datum], "2019-12-30T00:00:00Z", None, None)
            .unwrap();
        std::sync::Arc::new(crate::StoreHandle::writer_only(store))
    }

    fn lapse_count(store: &SharedStore) -> usize {
        let types = [quipu::store::lapse::LAPSE_EVENT.to_string()];
        store
            .lock()
            .events_after(0, 10, Some(&types), None)
            .unwrap()
            .len()
    }

    async fn wait_for_one_lapse(store: &SharedStore) {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while lapse_count(store) != 1 {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn scheduled_first_pass_emits_a_passed_deadline() {
        let store = store_with_passed_deadline();
        let task = spawn(&store);
        wait_for_one_lapse(&store).await;
        task.abort();
    }

    /// A primary configured `read_only` refuses writes, so the background
    /// start must not run the sweep that appends events and marks. The
    /// writable start over an identical store is the control: it fires.
    #[tokio::test]
    async fn a_read_only_primary_never_sweeps() {
        let config = quipu::QuipuConfig::default();
        let read_only = store_with_passed_deadline();
        super::super::start(read_only.clone(), &config, true);
        let writable = store_with_passed_deadline();
        super::super::start(writable.clone(), &config, false);
        wait_for_one_lapse(&writable).await;
        // The sweep's first tick is immediate; give a read-only one ample time.
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        assert_eq!(lapse_count(&read_only), 0);
    }
}
