//! Bounded feed collection and atomic local replay through the shared decoder.
use super::*;
use crate::store::changes::Capture;
use std::collections::BTreeMap;

const MAX_ROWS: u64 = 262_144;
const MAX_BYTES: u64 = 64 << 20;

fn digest(store: &Store, entry: &MiniForkEntry) -> Result<String> {
    let journals = entry
        .writable
        .iter()
        .map(|g| {
            super::super::member_journal_with_budget(
                store,
                store.latest_tx_id()?,
                g,
                entry.base_row_budget,
            )
        })
        .collect::<Result<Vec<_>>>()?;
    super::super::base_digest(&journals)
}

pub(super) fn prepare(home: &Store, mini: &MiniQuipu, _timestamp: &str) -> Result<Intent> {
    let entry = mini.entry();
    let head = mini.store().latest_tx_id()?;
    if entry.last_merge.as_ref().is_some_and(|last| last.held > 0)
        || super::super::retire::verify_receipts(home, &entry.name)?
            .last()
            .is_some_and(|r| r.held > 0)
    {
        return Err(refused(
            Refusal::RefreshUnmerged,
            "merge held remainder first",
        ));
    }
    if super::super::retire::fenced(mini.store())?.is_some() {
        return Err(refused(Refusal::RetiredFence, "local writer retired"));
    }
    let refreshed_head: Option<i64> = if has_table(mini.store(), "mini_refresh_heads")? {
        mini.store()
            .conn
            .query_row(
                "SELECT head FROM mini_refresh_heads WHERE cut=?1",
                [entry.base.local_tx],
                |r| r.get(0),
            )
            .optional()?
    } else {
        None
    };
    let clean = match entry.merged_head {
        Some(merged) => head == merged,
        None if refreshed_head.is_some() => refreshed_head == Some(head),
        None => !mini
            .store()
            .conn
            .prepare("SELECT 1 FROM transactions WHERE source IS NULL OR source != ?1")?
            .exists([format!("mini-quipu:{}", entry.name)])?,
    };
    let expected = entry
        .last_merge
        .as_ref()
        .map_or(&entry.base_digest, |last| &last.head_digest);
    if !clean || digest(mini.store(), entry)? != *expected {
        return Err(refused(
            Refusal::RefreshUnmerged,
            "merge local proposals before refresh",
        ));
    }
    crate::mini_declaration_binding::verify(&mini.store().conn)?;
    let local_shapes = mini.store().get_combined_shapes()?.unwrap_or_default();
    if crate::client_changeset::digest(local_shapes.as_bytes()) != entry.shapes_hash {
        return Err(refused(
            Refusal::ShapePinDrift,
            "local shape pin differs from home registration",
        ));
    }
    let shapes = home.get_combined_shapes()?.unwrap_or_default();
    if crate::client_changeset::digest(shapes.as_bytes()) != entry.shapes_hash {
        return Err(refused(
            Refusal::ShapePinDrift,
            "home shapes changed; re-fork",
        ));
    }
    let mut graphs = Vec::new();
    for iri in &entry.writable {
        graphs.push(if iri == crate::schema::ROOT_GRAPH_IRI {
            0
        } else {
            home.committed_graph_id(iri)?
                .ok_or_else(|| refused(Refusal::ReforkRequired, "home member absent"))?
        });
    }
    let mut after = entry.base.local_tx;
    let mut records = Vec::new();
    let (mut rows, mut bytes) = (0, 0);
    loop {
        let counts = home.tx_rows_in_graphs(after, 128, &graphs)?;
        if counts.is_empty() {
            home.changes_in_graphs(after, 1, Capture::OldAndNewValues, &graphs)
                .map_err(|_| {
                    refused(Refusal::ReforkRequired, "home feed cannot certify the gap")
                })?;
            break;
        }
        for &(tx, count) in &counts {
            rows += count;
            if rows > MAX_ROWS {
                return Err(refused(Refusal::RefreshLimit, "feed row budget exceeded"));
            }
            bytes += home.tx_encoded_bound(tx, &graphs, MAX_BYTES)?;
            if bytes > MAX_BYTES {
                return Err(refused(Refusal::RefreshLimit, "feed byte budget exceeded"));
            }
        }
        let page = home
            .changes_in_graphs(after, 128, Capture::OldAndNewValues, &graphs)
            .map_err(|_| refused(Refusal::ReforkRequired, "home feed cannot serve the gap"))?;
        if page.next_tx <= after {
            return Err(refused(
                Refusal::ReforkRequired,
                "home feed failed to advance",
            ));
        }
        after = page.next_tx;
        records.extend(page.records);
    }
    let through = home.latest_tx_id()?;
    let mut next = entry.clone();
    next.base.local_tx = through;
    next.base_digest = digest(home, entry)?;
    next.merged_head = None;
    next.last_merge = None;
    let id: String = home
        .conn
        .query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))?;
    Ok(Intent {
        resets: reset::prepare(home, mini)?,
        old: entry.clone(),
        next,
        before: head,
        receipt: RefreshReceipt {
            id,
            from: entry.base.local_tx,
            through,
            rows_applied: records.len(),
        },
        records,
    })
}

pub(super) fn apply(
    mini: &mut MiniQuipu,
    intent: &Intent,
    timestamp: &str,
    fault: &mut impl FnMut(&str) -> Result<()>,
) -> Result<()> {
    let store = &mut mini.store;
    store.conn.execute_batch("SAVEPOINT mini_refresh_apply")?;
    let outcome = (|| -> Result<()> {
        if state::marker(store)?.as_deref() != Some(intent.receipt.id.as_str()) {
            return Err(refused(
                Refusal::RefreshPending,
                "local fence missing or replaced",
            ));
        }
        crate::mini_declaration_binding::verify(&store.conn)?;
        let json: String = store.conn.query_row(
            "SELECT entry FROM mini_quipu_identity WHERE id=1",
            [],
            |r| r.get(0),
        )?;
        let local: MiniForkEntry =
            serde_json::from_str(&json).map_err(|e| Error::Serialization(e.to_string()))?;
        if local == intent.next && digest(store, &intent.next)? == intent.next.base_digest {
            return Ok(());
        }
        if store.latest_tx_id()? != intent.before
            || digest(store, &intent.old)?
                != intent
                    .old
                    .last_merge
                    .as_ref()
                    .map_or(&intent.old.base_digest, |last| &last.head_digest)
                    .as_str()
        {
            return Err(refused(
                Refusal::RefreshPending,
                "local state changed across refresh recovery",
            ));
        }
        state::remove_fence(store)?;
        reset::apply(store, &intent.resets, timestamp)?;
        let mut grouped: BTreeMap<(i64, String), Vec<&serde_json::Value>> = BTreeMap::new();
        for record in &intent.records {
            let source_tx = record["tx"]
                .as_i64()
                .ok_or_else(|| refused(Refusal::ReforkRequired, "feed lacks transaction"))?;
            let graph = record["graph"]
                .as_str()
                .ok_or_else(|| refused(Refusal::ReforkRequired, "feed lacks graph"))?;
            grouped
                .entry((source_tx, graph.to_owned()))
                .or_default()
                .push(record);
        }
        // The enclosing transaction hides all intermediate source transactions.
        for ((_, graph), records) in grouped {
            let at = records[0]["timestamp"].as_str().unwrap_or(timestamp);
            let mut datums = Vec::new();
            for record in records {
                datums.push(
                    crate::applier::record_to_datum(store, record, at)?.map_err(|_| {
                        refused(
                            Refusal::ReforkRequired,
                            "feed record cannot be reproduced exactly",
                        )
                    })?,
                );
            }
            let g = if graph == "ROOT" {
                0
            } else {
                store.committed_graph_id(&graph)?.ok_or_else(|| {
                    refused(
                        Refusal::MembershipMismatch,
                        "feed graph outside local members",
                    )
                })?
            };
            // Shared native replay is authorized only by the retained home intent.
            store.transact_graph_batches_tx(&[(g, datums)], at, None, Some("mini-refresh"))?;
            fault("mid-apply")?;
        }
        if digest(store, &intent.next)? != intent.next.base_digest {
            return Err(refused(
                Refusal::DigestDrift,
                "replay does not equal target home cut",
            ));
        }
        store.conn.execute(
            "UPDATE mini_quipu_identity SET entry=?1 WHERE id=1",
            [serde_json::to_string(&intent.next)
                .map_err(|e| Error::Serialization(e.to_string()))?],
        )?;
        store.conn.execute_batch("CREATE TABLE IF NOT EXISTS mini_refresh_heads (id INTEGER PRIMARY KEY CHECK(id=1), cut INTEGER NOT NULL, head INTEGER NOT NULL)")?;
        store.conn.execute(
            "INSERT OR REPLACE INTO mini_refresh_heads VALUES(1,?1,?2)",
            params![intent.next.base.local_tx, store.latest_tx_id()?],
        )?;
        state::fence(store, &intent.receipt.id)?;
        Ok(())
    })();
    match outcome {
        Ok(()) => Ok(crate::store::release::release(
            &store.conn,
            "mini_refresh_apply",
        )?),
        Err(error) => {
            crate::store::release::rollback_release(&store.conn, "mini_refresh_apply")?;
            Err(error)
        }
    }
}
