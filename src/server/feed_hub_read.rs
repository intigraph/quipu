//! The hub's one reader (docs/design/event-push.md §2): it reads each new
//! transaction once, unfiltered, into the shared ring, with the membership of
//! every live `member` condition, and moves the ring's head.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use std::time::Duration;

use quipu::store::changes::member::MemberSpec;
use quipu::store::changes::{BoundedPage, Capture, PageBudget, PageScope};
use serde_json::{Value, json};

use super::{Entry, Hub, Members, PAGE_TXS, RING_BYTES};
use crate::{StoreHandle, base::blocking};

/// The hub's one reader: read every new transaction after the head, then
/// wait for the next commit. Ends when the store is gone.
pub(super) async fn read_loop(store: Weak<StoreHandle>, hub: Arc<Hub>) {
    let Some(mut hints) = store.upgrade().map(|s| s.commit_wake.subscribe()) else {
        return;
    };
    hints.borrow_and_update();
    loop {
        let Some(shared) = store.upgrade() else {
            return;
        };
        let reader = hub.clone();
        let read = blocking(move || {
            // Let the hinted commit finish before reading it.
            drop(shared.writer.lock());
            let store = shared.read();
            let observed_at = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|e| quipu::Error::InvalidValue(e.to_string()))?
                .as_secs_f64();
            store.with_change_snapshot(|store| read_new(store, &reader, observed_at))?;
            Ok(())
        })
        .await;
        if read.is_err() {
            // Unreadable: empty the ring so subscribers page the store, which
            // reports the failure to each of them.
            if let Ok(mut ring) = hub.ring.lock() {
                ring.ready = false;
                ring.observed_at = None;
                ring.entries.clear();
                ring.bytes = 0;
            }
        }
        let interval = if hub.progress_users.load(Ordering::Relaxed) > 0 {
            60
        } else {
            3600
        };
        tokio::select! {
            result = hints.changed() => { if result.is_err() { return; } },
            () = hub.progress_wake.notified() => {},
            () = tokio::time::sleep(Duration::from_secs(interval)) => {},
        }
    }
}

/// Read every transaction after the ring's head into the ring.
fn read_new(read: &quipu::Store, hub: &Hub, observed_at: f64) -> quipu::Result<()> {
    let boundaries = read.member_migration_boundaries()?;
    let Ok(source) = read.store_id().and_then(|id| Ok((id, read.log_epoch()?))) else {
        return Err(quipu::Error::InvalidValue(
            "change observation incomplete".into(),
        ));
    };
    let source = json!({"store_id": source.0, "log_epoch": source.1});
    let mut moved = false;
    {
        let Ok(mut ring) = hub.ring.lock() else {
            return Err(quipu::Error::InvalidValue(
                "change observation incomplete".into(),
            ));
        };
        // In-flight pages may move the ring head before the snapshot is fully
        // scanned. Never pair that partial head with the previous timestamp.
        ring.observed_at = None;
        if !ring.ready || ring.source != source || ring.boundaries != boundaries {
            // First read, or a different history: start empty at the head.
            let Ok(head) = read.latest_tx_id() else {
                return Err(quipu::Error::InvalidValue(
                    "change observation incomplete".into(),
                ));
            };
            ring.entries.clear();
            ring.bytes = 0;
            ring.floor = head;
            ring.head = head;
            ring.source = source.clone();
            ring.boundaries = boundaries;
            ring.ready = true;
            moved = true;
        }
    }
    // A wake with nothing new (a hint for a commit already read, or one that
    // wrote no facts) costs one id lookup, never a page read.
    let Ok(latest) = read.latest_tx_id() else {
        return Err(quipu::Error::InvalidValue(
            "change observation incomplete".into(),
        ));
    };
    // With no `member` subscriber this is empty and costs no read.
    let specs = hub.member_specs();
    let scope = PageScope::all(Capture::OldAndNewValues);
    let mut pages = 0;
    loop {
        let head = match hub.ring.lock() {
            Ok(ring) => ring.head,
            Err(_) => return Err(quipu::Error::InvalidValue("change ring unavailable".into())),
        };
        if latest <= head {
            break;
        }
        pages += 1;
        if pages > 16 && hub.progress_users.load(Ordering::Relaxed) > 0 {
            return Err(quipu::Error::InvalidValue(
                "change observation page budget exhausted".into(),
            ));
        }
        hub.reads.fetch_add(1, Ordering::Relaxed);
        let Ok(page) = read.changes_page(head, PAGE_TXS, &scope, PageBudget::default()) else {
            return Err(quipu::Error::InvalidValue(
                "change observation incomplete".into(),
            ));
        };
        let page = match page {
            BoundedPage::Page(page) => page,
            BoundedPage::Oversized(tx) => {
                // Not held for everyone: the ring starts again after it, so
                // each subscriber reads this transaction from the store.
                let Ok(mut ring) = hub.ring.lock() else {
                    return Err(quipu::Error::InvalidValue(
                        "change observation incomplete".into(),
                    ));
                };
                ring.entries.clear();
                ring.bytes = 0;
                ring.floor = tx.page.next_tx;
                ring.head = tx.page.next_tx;
                moved = true;
                continue;
            }
        };
        if page.records.is_empty() {
            return Err(quipu::Error::InvalidValue(
                "change observation backlog gap".into(),
            ));
        }
        // A short page reached the head: no second read to learn that.
        let short = page.next_tx == page.watermark_tx;
        let mut by_tx: std::collections::BTreeMap<i64, Vec<Value>> = Default::default();
        for record in page.records {
            by_tx
                .entry(record["tx"].as_i64().unwrap_or_default())
                .or_default()
                .push(record);
        }
        let members: Vec<HashMap<MemberSpec, Members>> = by_tx
            .iter()
            .map(|(tx, records)| members_of(read, hub, &specs, *tx, records))
            .collect();
        let Ok(mut ring) = hub.ring.lock() else {
            return Err(quipu::Error::InvalidValue(
                "change observation incomplete".into(),
            ));
        };
        for ((tx, records), member) in by_tx.into_iter().zip(members) {
            let bytes = records.iter().map(|r| r.to_string().len()).sum::<usize>()
                + member
                    .values()
                    .flatten()
                    .map(|(g, e)| g.len() + e.len())
                    .sum::<usize>();
            ring.entries.push_back(Entry {
                tx,
                records: Arc::new(records),
                watermark_tx: page.watermark_tx,
                watermark_timestamp: page.watermark_timestamp.clone(),
                bytes,
                member,
            });
            ring.bytes += bytes;
            ring.head = tx;
        }
        while ring.bytes > RING_BYTES {
            let Some(old) = ring.entries.pop_front() else {
                break;
            };
            ring.bytes -= old.bytes;
            ring.floor = old.tx;
        }
        moved = true;
        if short {
            break;
        }
    }
    let mut ring = hub
        .ring
        .lock()
        .map_err(|_| quipu::Error::InvalidValue("change ring unavailable".into()))?;
    if ring.head != latest {
        return Err(quipu::Error::InvalidValue(
            "change observation did not reach snapshot head".into(),
        ));
    }
    ring.observed_at = Some(observed_at);
    hub.observations.fetch_add(1, Ordering::Relaxed);
    if moved || hub.progress_users.load(Ordering::Relaxed) > 0 {
        hub.head.send_replace(ring.head);
    }
    Ok(())
}

/// Membership of one transaction's subjects for each live condition: one
/// batched read per condition (per 500 subjects). A condition whose read
/// fails is left out, so its subscribers catch up from the store over this
/// transaction and hear the failure there; a condition naming a term the
/// store has never seen holds for nobody.
fn members_of(
    read: &quipu::Store,
    hub: &Hub,
    specs: &[MemberSpec],
    tx: i64,
    records: &[Value],
) -> HashMap<MemberSpec, Members> {
    let mut out = HashMap::new();
    if specs.is_empty() {
        return out;
    }
    let mut labels: HashMap<(i64, i64), (String, String)> = HashMap::new();
    for record in records {
        match read.record_pair(record) {
            Ok(Some(pair)) => {
                let label = |key: &str| record[key].as_str().unwrap_or_default().to_string();
                labels.insert(pair, (label("graph"), label("entity")));
            }
            Ok(None) => {}
            // Unresolvable: no condition is recorded, so all catch up.
            Err(_) => return out,
        }
    }
    let pairs: Vec<(i64, i64)> = labels.keys().copied().collect();
    for spec in specs {
        let found = match read.member_condition(spec) {
            Ok(None) => Ok(HashSet::new()),
            Ok(Some(condition)) => read.member_pairs(tx, &condition, &pairs).map(|(found, n)| {
                hub.member_reads.fetch_add(n, Ordering::Relaxed);
                found
            }),
            Err(e) => Err(e),
        };
        if let Ok(found) = found {
            let members = found
                .iter()
                .filter_map(|p| labels.get(p).cloned())
                .collect();
            out.insert(spec.clone(), members);
        }
    }
    out
}
