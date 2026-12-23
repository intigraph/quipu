//! Verify coverage and install its shape history in the same transaction.
use super::{Applier, Json, Outcome, Result, Signed, Store, parse_nonce, refused};
use rusqlite::params;

impl Applier {
    pub(super) fn stream_coverage(&mut self, store: &Store, frame: &Json) -> Result<Outcome> {
        let session = self.session().unwrap_or_default().to_string();
        let seq = frame["frame_seq"].as_u64().unwrap_or_default();
        let (Some(watermark), Some(nonce)) = (
            frame["watermark"].as_i64(),
            frame["nonce"]
                .as_str()
                .or(frame["nonce"].is_null().then_some("")),
        ) else {
            return Ok(self.fault());
        };
        let Some((scope, source)) = self.signing_context(frame) else {
            return Ok(self.fault());
        };
        let signed = Signed::Coverage {
            session: &session,
            store_id: &source.store_id,
            log_epoch: &source.log_epoch,
            scope: &scope,
            frame_seq: seq,
            watermark,
            nonce,
        };
        if !self.signed_by_source(frame, &signed) {
            // Unsigned or wrongly signed coverage proves nothing.
            return Ok(self.fault());
        }
        if let Some(outcome) = self.check_source(&source) {
            return Ok(outcome);
        }
        // Coverage follows the transactions it covers and never regresses.
        let last_tx = self.stream.session.as_ref().map_or(0, |s| s.last_tx);
        if self.chunk.is_some()
            || watermark < last_tx
            || self.stream.coverage.is_some_and(|c| watermark < c)
        {
            return Ok(self.fault());
        }
        let time = frame["source_time"].as_str();
        if let Some(t) = time {
            let Some(trust) = &self.stream.trust else {
                return Ok(self.fault());
            };
            let bytes = crate::replicate_wire::time_message(
                frame["signature"].as_str().unwrap_or_default(),
                t,
            );
            if !crate::signing::verify_hex(
                &trust.public_key_hex,
                &bytes,
                frame["time_signature"].as_str().unwrap_or_default(),
            ) {
                return Ok(self.fault());
            }
        }
        let transaction = store.conn.unchecked_transaction()?;
        // A facts-only relay installs no shapes, even if a frame carries them.
        let revision = if self.stream.pinned_store.is_some() && !self.stream.facts_only {
            let Some(trust) = &self.stream.trust else {
                return Ok(self.fault());
            };
            let Some(revision) = crate::replicate_shapes::install(
                store,
                frame,
                &trust.public_key_hex,
                self.stream.shapes_revision.as_deref(),
            )?
            else {
                self.end_session();
                return Ok(refused("missing or mismatched shapes revision"));
            };
            Some(revision)
        } else {
            None
        };
        if let Some(t) = time {
            store.conn.execute(
                "INSERT OR REPLACE INTO replica_coverage_time VALUES (1, ?1, ?2)",
                params![watermark, t],
            )?;
        }
        store.conn.execute(
            "INSERT INTO replica_coverage (id, store_id, log_epoch, watermark) VALUES (1, ?1, ?2, ?3) \
             ON CONFLICT(id) DO UPDATE SET store_id = ?1, log_epoch = ?2, watermark = ?3",
            params![source.store_id, source.log_epoch, watermark],
        )?;
        transaction.commit()?;
        self.stream.shapes_revision = revision;
        self.stream.coverage = Some(watermark);
        self.stream.covered = Some(source);
        if let Some(s) = self.stream.session.as_mut() {
            s.last_tx = s.last_tx.max(watermark);
        }
        let answered = parse_nonce(nonce).and_then(|n| self.stream.outstanding.remove(&n));
        Ok(match answered {
            Some(t_send_ms) => {
                self.stream.proof = Some((t_send_ms, watermark));
                Outcome::ProofAccepted { t_send_ms }
            }
            None => Outcome::CoverageAdvanced { watermark },
        })
    }
}
