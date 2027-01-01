use super::*;
impl Session {
    /// How many transactions after `after` (in the store's own numbering) one
    /// page takes under the limits (local-sync-mode.md §6), and whether those
    /// are every transaction after it. Sizes are counted from SQL lengths, so
    /// an oversized transaction is refused, and a page is cut at its budget,
    /// before any record is built. `Err` is the `tx_too_large` reason, when
    /// the first transaction alone is over the transaction limits.
    pub(super) fn budget(
        &self,
        store: &Store,
        after: i64,
        max_txs: usize,
    ) -> Result<std::result::Result<(usize, bool), String>> {
        let counts = store.tx_rows_in_graphs(after, max_txs, &self.graphs)?;
        self.fit(store, &counts, max_txs)
    }

    fn fit(
        &self,
        store: &Store,
        counts: &[(i64, u64)],
        max_txs: usize,
    ) -> Result<std::result::Result<(usize, bool), String>> {
        let limits = self.limits;
        let (mut take, mut rows, mut bytes) = (0, 0, 0);
        for &(tx, tx_rows) in counts {
            // Rows first: a transaction over the row limit is refused without
            // reading its records at all.
            let tx_bytes = if tx_rows > limits.tx_max_rows {
                None
            } else {
                Some(store.tx_encoded_bound(tx, &self.graphs, limits.tx_max_bytes)?)
            };
            if tx_bytes.is_none_or(|b| b > limits.tx_max_bytes) {
                if take == 0 {
                    let size = tx_bytes.map_or_else(
                        || format!("{tx_rows} rows"),
                        |b| format!("over {b} encoded bytes"),
                    );
                    return Ok(Err(format!(
                        "source tx {tx} has {size} in scope; the limit is {} rows and {} bytes",
                        limits.tx_max_rows, limits.tx_max_bytes
                    )));
                }
                break;
            }
            let tx_bytes = tx_bytes.unwrap_or_default();
            if take > 0
                && (rows + tx_rows > limits.page_max_rows
                    || bytes + tx_bytes > limits.page_max_bytes)
            {
                break;
            }
            rows += tx_rows;
            bytes += tx_bytes;
            take += 1;
        }
        Ok(Ok((take, counts.len() < max_txs && take == counts.len())))
    }

    /// The next page of whole source transactions on a source store.
    pub(super) fn source_page(
        &self,
        store: &Store,
        max_txs: usize,
        published: Option<i64>,
    ) -> Result<Outcome> {
        if store.store_id()? != self.store_id || store.log_epoch()? != self.log_epoch {
            return Ok(Outcome::EpochEnd);
        }
        if let Some(head) = published {
            // Use the same transaction ids for sizing and framing. In particular,
            // an empty page must never fetch an applied, unpublished transaction.
            let counts = store.tx_rows_through(self.cursor, max_txs, &self.graphs, head)?;
            let (take, full) = match self.fit(store, &counts, max_txs)? {
                Ok(taken) => taken,
                Err(reason) => return Ok(Outcome::TooLarge(reason)),
            };
            let mut by_tx = BTreeMap::new();
            for &(tx, count) in &counts[..take] {
                let mut records = Vec::new();
                let rows = store.records_for_tx(
                    tx,
                    Capture::OldAndNewValues,
                    Some(&self.graphs),
                    &Default::default(),
                    &mut records,
                )?;
                if rows as u64 != count {
                    return Err(Error::CannotVerify("incomplete owner transaction".into()));
                }
                by_tx.insert(tx, records);
            }
            return Ok(Outcome::Page(Page { by_tx, full, head }));
        }
        let (take, full) = match self.budget(store, self.cursor, max_txs)? {
            Ok(taken) => taken,
            Err(reason) => return Ok(Outcome::TooLarge(reason)),
        };
        let page = store.changes_in_graphs(
            self.cursor,
            take.max(1),
            Capture::OldAndNewValues,
            &self.graphs,
        )?;
        let mut by_tx: BTreeMap<i64, Vec<Json>> = BTreeMap::new();
        for record in page.records {
            by_tx
                .entry(record["tx"].as_i64().unwrap_or_default())
                .or_default()
                .push(record);
        }
        Ok(Outcome::Page(Page {
            by_tx,
            full,
            head: page.watermark_tx,
        }))
    }
}
