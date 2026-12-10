//! Writable-member feed replay inside the single local refresh transaction.
use std::collections::BTreeMap;

use rusqlite::{Transaction, TransactionBehavior, params};
use serde_json::Value as Json;

use super::{RefreshReceipt, clean, digest, encode, fence, save_local};
use crate::{Result, Store, mini_quipu_refusal::Refusal, store::changes::Capture};

/// All supported history removal changes the feed epoch, including freeze and
/// thaw. A sparse member feed is otherwise valid: an empty page proves no
/// member writes before its watermark, rather than a missing transaction.
pub(super) fn serve(home: &Store, entry: &super::MiniForkEntry, target: i64) -> Result<()> {
    if home.store_id()? != entry.base.store_id
        || home.log_epoch()? != entry.base.log_epoch
        || entry.base.local_tx < 0
        || target < entry.base.local_tx
        || target > home.latest_tx_id()?
    {
        return Err(
            Refusal::ReforkRequired.error("home no longer serves the recorded cut and epoch")
        );
    }
    Ok(())
}

fn graphs(home: &Store, entry: &super::MiniForkEntry) -> Result<Vec<i64>> {
    entry
        .writable
        .iter()
        .map(|iri| {
            if iri == crate::schema::ROOT_GRAPH_IRI {
                Ok(0)
            } else {
                home.committed_graph_id(iri)?.ok_or_else(|| {
                    Refusal::ReforkRequired.error("home no longer serves a writable member")
                })
            }
        })
        .collect()
}

pub(super) fn apply(
    home: &Store,
    mini: &Store,
    receipt: &mut RefreshReceipt,
    phase: &mut impl FnMut(&str) -> Result<()>,
) -> Result<()> {
    let tx = Transaction::new_unchecked(&mini.conn, TransactionBehavior::Immediate)?;
    if clean(mini, &receipt.before)? != receipt.old_head {
        return Err(Refusal::RefreshUnmerged.error("local work changed after refresh preparation"));
    }
    fence(mini, false)?;
    let graph_ids = graphs(home, &receipt.before)?;
    let target = receipt.after.base.local_tx;
    let mut cursor = receipt.before.base.local_tx;
    let mut count = 0;
    while cursor < target {
        let page = home
            .changes_in_graphs(cursor, 128, Capture::OldAndNewValues, &graph_ids)
            .map_err(|_| Refusal::ReforkRequired.error("home cannot serve the refresh gap"))?;
        if page.watermark_tx < target || page.log_epoch != receipt.before.base.log_epoch {
            return Err(Refusal::ReforkRequired.error("home feed no longer covers the target cut"));
        }
        let mut transactions: BTreeMap<i64, Vec<Json>> = BTreeMap::new();
        for record in page.records {
            let source_tx = record["tx"].as_i64().ok_or_else(|| {
                Refusal::ReforkRequired.error("home feed record has no transaction")
            })?;
            if source_tx <= target {
                transactions.entry(source_tx).or_default().push(record);
            }
        }
        for records in transactions.values() {
            count += records.len();
            replay(mini, &receipt.before, records)?;
            phase("transaction-applied")?;
        }
        if page.next_tx <= cursor || page.next_tx >= target {
            break;
        }
        cursor = page.next_tx;
    }
    // Even a reference-only burst gets a new local baseline marker. Its source
    // distinguishes the refreshed clean head from ordinary local transactions.
    mini.conn.execute(
        "INSERT INTO transactions(timestamp,source) VALUES (?1,?2)",
        params![
            receipt.before.created_at,
            format!("mini-quipu:{}", receipt.before.name)
        ],
    )?;
    let head = mini.conn.last_insert_rowid();
    crate::transaction_auth::record(&mini.conn, head)?;
    crate::mini_declaration_binding::record(&mini.conn, head)?;
    if digest(mini, &receipt.after, head)? != receipt.after.base_digest {
        return Err(Refusal::ReforkRequired.error("replayed feed does not reproduce the home cut"));
    }
    mini.conn.execute(
        "UPDATE mini_quipu_identity SET entry=?1 WHERE id=1",
        [encode(&receipt.after)?],
    )?;
    receipt.new_head = Some(head);
    receipt.rows_applied = count;
    save_local(mini, receipt)?;
    fence(mini, true)?;
    phase("before-local-commit")?;
    tx.commit()?;
    phase("local-committed")?;
    Ok(())
}

fn replay(mini: &Store, entry: &super::MiniForkEntry, records: &[Json]) -> Result<()> {
    // One source tx can contain equal claims in distinct graphs; the local
    // fact key omits g. Separate local tx ids preserve all effects, with the
    // encompassing refresh transaction providing atomicity across members.
    let mut by_graph: BTreeMap<&str, Vec<&Json>> = BTreeMap::new();
    for record in records {
        let graph = record["graph"]
            .as_str()
            .ok_or_else(|| Refusal::ReforkRequired.error("feed record has no graph"))?;
        by_graph.entry(graph).or_default().push(record);
    }
    for (graph, records) in by_graph {
        let iri = if graph == "ROOT" {
            crate::schema::ROOT_GRAPH_IRI
        } else {
            graph
        };
        if !entry.writable.iter().any(|w| w == iri) {
            return Err(Refusal::MembershipMismatch.error("feed escaped writable members"));
        }
        let g = if graph == "ROOT" {
            0
        } else {
            mini.committed_graph_id(iri)?.ok_or_else(|| {
                Refusal::MembershipMismatch.error("writable member is absent locally")
            })?
        };
        let timestamp = records[0]["timestamp"]
            .as_str()
            .ok_or_else(|| Refusal::ReforkRequired.error("feed transaction has no timestamp"))?;
        mini.conn.execute(
            "INSERT INTO transactions(timestamp,source) VALUES (?1,'mini-refresh')",
            [timestamp],
        )?;
        let tx = mini.conn.last_insert_rowid();
        crate::transaction_auth::record(&mini.conn, tx)?;
        for record in records {
            let datum = crate::applier::record_to_datum(mini, record, timestamp)?
                .map_err(|detail| Refusal::ReforkRequired.error(detail))?;
            let v = datum.value.to_bytes();
            if datum.op == crate::types::Op::Retract {
                mini.conn.execute(
                    "UPDATE facts SET valid_to=?1,retracted_tx=?2 \
                    WHERE e=?3 AND a=?4 AND v=?5 AND g=?6 AND op=1 AND valid_to IS NULL",
                    params![datum.valid_to, tx, datum.entity, datum.attribute, v, g],
                )?;
            }
            // A bounded assertion is history, just as it is in a fresh mini.
            // Retraction audit rows preserve the feed's own interval.
            let valid_to = if datum.op == crate::types::Op::Retract {
                record["valid_to"].as_str()
            } else {
                datum.valid_to.as_deref()
            };
            mini.conn.execute(
                "INSERT INTO facts(e,a,v,g,tx,valid_from,valid_to,op) \
                VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                params![
                    datum.entity,
                    datum.attribute,
                    v,
                    g,
                    tx,
                    datum.valid_from,
                    valid_to,
                    datum.op as i32
                ],
            )?;
        }
        crate::mini_declaration_binding::record(&mini.conn, tx)?;
    }
    Ok(())
}
