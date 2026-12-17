//! Bounded indexed source snapshot. No sink transaction overlaps this read.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

const MAX_BYTES: usize = 4 * 1024 * 1024;

pub(super) fn read(
    store: &Store,
    binding: &Binding,
    start: Position,
    captures: &[&Capture],
) -> Result<Page> {
    read_budget(store, binding, start, captures, 5000)
}

fn read_budget(
    store: &Store,
    binding: &Binding,
    start: Position,
    captures: &[&Capture],
    millis: u64,
) -> Result<Page> {
    if !store.conn.is_autocommit() || captures.len() > MAX_ROWS {
        return Err(refuse("independent bounded source read required"));
    }
    let deadline = crate::time::Deadline::after_millis(millis);
    let _budget = crate::sparql::ProgressGuard::install(&store.conn, deadline)?;
    let snapshot = store.conn.unchecked_transaction()?;
    if store.store_id()? != binding.store_id || store.log_epoch()? != binding.log_epoch {
        return Err(refuse("source lineage drift"));
    }
    let mut supplied = BTreeMap::new();
    let mut positions = Vec::new();
    let mut seen = BTreeSet::new();
    let mut bytes = 0usize;
    for capture in captures {
        if deadline.passed() {
            return Err(refuse("source deadline"));
        }
        let size: i64 = store.conn.query_row(
            "SELECT length(data) FROM attest_receipts WHERE nonce=?1",
            [&capture.nonce],
            |r| r.get(0),
        )?;
        charge(&mut seen, &mut bytes, &capture.nonce, size)?;
        capture.verify_in_snapshot(store, binding.generation)?;
        let Completion::NativeRelease(tx) = capture.completion else {
            return Err(refuse("completion"));
        };
        let position = Position {
            tx,
            nonce: capture.nonce.clone(),
        };
        if position <= start {
            positions.push(position);
        }
        if supplied.insert(capture.nonce.as_str(), *capture).is_some() {
            return Err(refuse("duplicate capture"));
        }
    }
    // A retained cursor anchor is mandatory. Missing/pruned history cannot
    // silently turn into an empty continuation page.
    if start.tx > 0 {
        let size: i64 = store.conn.query_row(
            "SELECT length(data) FROM attest_receipts WHERE nonce=?1",
            [&start.nonce],
            |r| r.get(0),
        )?;
        charge(&mut seen, &mut bytes, &start.nonce, size)?;
        let (receipt, tx) = store
            .attest_receipt(&start.nonce)?
            .ok_or_else(|| refuse("missing cursor history"))?;
        if tx != Some(start.tx)
            || receipt.challenge.nonce != start.nonce
            || receipt.content_hash != crate::share::sha256(&receipt.challenge.message()?)
            || receipt.challenge.domain != crate::store::attested_write::DOMAIN
            || !store.attest_verify_receipt(&start.nonce)?
        {
            return Err(refuse("changed cursor history"));
        }
    }
    // INDEXED BY is intentional: an old/missing schema refuses, never scans.
    let upper: Option<Position> = store
        .conn
        .query_row(
            "SELECT tx,nonce FROM attest_receipts INDEXED BY attest_receipts_source_order
         WHERE tx>0 ORDER BY tx DESC,nonce DESC LIMIT 1",
            [],
            |r| {
                Ok(Position {
                    tx: r.get(0)?,
                    nonce: r.get(1)?,
                })
            },
        )
        .optional()?;
    let new_limit =
        i64::try_from(MAX_ROWS - positions.len()).map_err(|_| refuse("source row budget"))?;
    if let Some(upper) = upper {
        if upper < start {
            return Err(refuse("source order regressed"));
        }
        let mut statement = store.conn.prepare(
            "SELECT tx,nonce,length(data) FROM attest_receipts INDEXED BY attest_receipts_source_order
             WHERE tx>0 AND (tx,nonce)>(?1,?2) AND (tx,nonce)<=(?3,?4)
             ORDER BY tx,nonce LIMIT ?5")?;
        let rows = statement.query_map(
            params![start.tx, start.nonce, upper.tx, upper.nonce, new_limit],
            |r| {
                Ok((
                    Position {
                        tx: r.get(0)?,
                        nonce: r.get(1)?,
                    },
                    r.get::<_, i64>(2)?,
                ))
            },
        )?;
        for row in rows {
            let (position, size) = row?;
            charge(&mut seen, &mut bytes, &position.nonce, size)?;
            positions.push(position);
        }
    }
    // Old captures reserved page space before the range query. Lost-ack
    // replay must still make progress when the next source page is full.
    if positions.len() > MAX_ROWS {
        return Err(refuse("source row budget"));
    }
    positions.sort();
    let mut records = Vec::new();
    for position in positions {
        if deadline.passed() {
            return Err(refuse("source deadline"));
        }
        let (receipt, tx) = store
            .attest_receipt(&position.nonce)?
            .ok_or_else(|| refuse("missing history"))?;
        let transaction = store
            .get_transaction(position.tx)?
            .ok_or_else(|| refuse("missing transaction"))?;
        if receipt.challenge.nonce != position.nonce
            || receipt.challenge.domain != crate::store::attested_write::DOMAIN
            || receipt.content_hash != crate::share::sha256(&receipt.challenge.message()?)
            || tx != Some(position.tx)
            || receipt.challenge.audience != binding.store_id
            || transaction.source.as_deref() != Some(super::super::SOURCE)
            || !store.attest_verify_receipt(&position.nonce)?
        {
            return Err(refuse("retained receipt identity"));
        }
        let capture = supplied.get(position.nonce.as_str());
        let (kind, evidence, report) = if let Some(capture) = capture {
            (
                "unclassified",
                Some(capture_digest(capture)?),
                Some(capture.report()),
            )
        } else {
            // A retained receipt alone proves neither enrollment nor generation.
            ("ambiguous-missing-capture", None, None)
        };
        let retained_bytes =
            serde_json::to_vec(&receipt).map_err(|_| refuse("receipt encoding"))?;
        let retained_digest = crate::share::sha256(&retained_bytes);
        let payload = serde_json::to_vec(&(
            "quipu-shadow-ledger/v1",
            binding,
            &position,
            &receipt.content_hash,
            retained_digest,
            kind,
            evidence,
            report,
        ))
        .map_err(|_| refuse("canonical record"))?;
        if payload.len() > MAX_ROW_BYTES {
            return Err(refuse("record byte budget"));
        }
        records.push(Record {
            context: capture.map(|_| classification::Context {
                actor: receipt.challenge.actor,
                timestamp: transaction.timestamp,
                proposal_len: receipt.challenge.proposal.datums.len(),
            }),
            position,
            payload,
            kind,
        });
    }
    if deadline.passed() {
        return Err(refuse("source deadline"));
    }
    snapshot.commit()?;
    Ok(Page { start, records })
}

fn capture_digest(capture: &Capture) -> Result<String> {
    let mut hash = Sha256::new();
    hash.update(b"quipu-native-capture/v1\0");
    let identity = serde_json::to_vec(&(
        &capture.scope.store,
        &capture.scope.epoch,
        capture.scope.generation,
        &capture.nonce,
        &capture.content_hash,
        &capture.graph,
        &capture.principal,
    ))
    .map_err(|_| refuse("capture identity encoding"))?;
    hash.update((identity.len() as u64).to_le_bytes());
    hash.update(identity);
    hash.update((capture.incoming.len() as u64).to_le_bytes());
    for datum in capture.incoming.iter() {
        hash.update(datum.entity.to_le_bytes());
        hash.update(datum.attribute.to_le_bytes());
        for bytes in [
            datum.value.to_bytes(),
            datum.valid_from.as_bytes().to_vec(),
            serde_json::to_vec(&datum.valid_to).map_err(|_| refuse("capture time"))?,
        ] {
            hash.update((bytes.len() as u64).to_le_bytes());
            hash.update(bytes);
        }
        hash.update((datum.op as i32).to_le_bytes());
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn charge(seen: &mut BTreeSet<String>, bytes: &mut usize, nonce: &str, size: i64) -> Result<()> {
    if nonce.len() > 1024 || size < 0 {
        return Err(refuse("receipt size"));
    }
    if seen.insert(nonce.to_owned()) {
        *bytes = bytes
            .saturating_add(usize::try_from(size).map_err(|_| refuse("receipt size"))?)
            .saturating_add(nonce.len());
    }
    if *bytes > MAX_BYTES {
        return Err(refuse("source byte budget"));
    }
    Ok(())
}

#[cfg(test)]
pub(super) fn expired_read(store: &Store, binding: &Binding) -> Result<Page> {
    read_budget(store, binding, Position::default(), &[], 0)
}
