use super::*;
use crate::feed_parts::{PartBuilder, RecordTooLarge};

impl Session {
    /// One transaction's frames: one `tx` frame, or begin/parts/commit when
    /// it does not fit. `false` when a single record exceeds a part.
    pub(super) fn tx_frames(&mut self, tx: i64, records: &[Json], out: &mut Vec<Frame>) -> bool {
        let seq = self.seq + 1;
        let body_digest = crate::replicate_wire::records_digest(records);
        let signature = self.transaction_signature(seq, tx, &body_digest, false);
        let data = json!({"session": self.id, "frame_seq": seq, "source": self.source(),
                          "source_tx": tx, "records": records, "signature": signature})
        .to_string();
        if self.part_max_len.is_none() && fits_frame_len(data.len()) {
            self.seq = seq;
            out.push(Frame {
                event: event::TX,
                data,
            });
            return true;
        }
        let builder = match self.part_max_len {
            Some(max_len) => PartBuilder::with_max_len(tx, max_len),
            None => PartBuilder::new(tx),
        };
        let mut builder = builder.in_session(&self.id, seq + 1);
        let mut parts = Vec::new();
        for record in records {
            match builder.push(record) {
                Ok(closed) => parts.extend(closed),
                Err(RecordTooLarge) => return false,
            }
        }
        let (last, summary) = builder.finish();
        parts.extend(last);
        let begin = self.next_seq();
        out.push(Frame {
            event: event::TX_BEGIN,
            data: json!({"session": self.id, "frame_seq": begin, "source_tx": tx,
                         "parts": summary.parts, "records": summary.records,
                         "digest": summary.digest, "since": self.since})
            .to_string(),
        });
        for part in parts {
            self.next_seq();
            out.push(Frame {
                event: event::TX_PART,
                data: part,
            });
        }
        let commit = self.next_seq();
        let signature = self.transaction_signature(commit, tx, &summary.digest, true);
        out.push(Frame {
            event: event::TX_COMMIT,
            data: json!({"session": self.id, "frame_seq": commit, "source_tx": tx,
                         "digest": summary.digest, "since": self.since,
                         "source": self.source(), "signature": signature})
            .to_string(),
        });
        true
    }

    fn transaction_signature(
        &self,
        frame_seq: u64,
        source_tx: i64,
        digest: &str,
        chunked: bool,
    ) -> String {
        self.identity.sign(&message(&Signed::Transaction {
            session: &self.id,
            store_id: &self.store_id,
            log_epoch: &self.log_epoch,
            scope: &self.scope,
            frame_seq,
            source_tx,
            digest,
            chunked,
        }))
    }
}
