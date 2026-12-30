//! Oversized-transaction parts: the one chunking scheme for feed frames.
//!
//! The change stream splits a transaction too large for one frame into
//! numbered parts (local-sync-mode.md §6, F6), and the as-of share sends a cut
//! the same way. Both build their parts here, so a follower checks one digest
//! scheme whichever surface the parts came from.
//!
//! Parts are built one record at a time and handed out as each one closes, so
//! a caller can write them to disk as they are made: memory holds one part,
//! never the whole transaction or cut.

use serde_json::Value;
use sha2::{Digest, Sha256};

/// Transport frame ceiling. A frame's data must fit with room for the SSE
/// `id:`/`event:` lines around it.
pub const MAX_FRAME_BYTES: usize = 1024 * 1024;

/// Whether a serialized frame body of `len` bytes fits the frame budget.
#[must_use]
pub fn fits_frame_len(len: usize) -> bool {
    len <= MAX_FRAME_BYTES.saturating_sub(64)
}

/// One record is larger than a frame can carry, so it cannot be split.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordTooLarge;

/// The totals a `begin` frame and a `commit` barrier repeat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartsSummary {
    /// Number of parts.
    pub parts: usize,
    /// Number of records across every part.
    pub records: usize,
    /// Total bytes of every part's data.
    pub bytes: usize,
    /// SHA-256 over the concatenated data of every part, in order, exactly as
    /// sent.
    pub digest: String,
}

/// Builds the parts of one transaction (or one cut) record by record.
///
/// Each part is `{"source_tx", "index", "digest_before", "records"}`, where
/// `digest_before` is the running digest over the parts before it, so a
/// consumer can check the stream as it arrives without a part hashing itself.
pub struct PartBuilder {
    source_tx: i64,
    max_len: usize,
    hasher: Sha256,
    /// The waiting records, each already serialized as compact JSON.
    chunk: Vec<String>,
    size: usize,
    index: usize,
    records: usize,
    bytes: usize,
    /// On the replication stream: the session, and the `frame_seq` of part 0.
    session: Option<(String, u64)>,
}

impl PartBuilder {
    /// A builder for the parts of `source_tx`, at the transport frame budget.
    #[must_use]
    pub fn new(source_tx: i64) -> Self {
        Self::with_max_len(source_tx, MAX_FRAME_BYTES.saturating_sub(64))
    }

    /// A builder whose parts are at most `max_len` bytes. Tests use a small
    /// budget to exercise splitting without megabyte fixtures.
    #[must_use]
    pub fn with_max_len(source_tx: i64, max_len: usize) -> Self {
        let mut builder = Self {
            source_tx,
            max_len,
            hasher: Sha256::new(),
            chunk: Vec::new(),
            size: 0,
            index: 0,
            records: 0,
            bytes: 0,
            session: None,
        };
        builder.size = builder.empty_len(0);
        builder
    }

    /// Parts for the replication stream (`replicate_wire`): each also names
    /// its `session` and its `frame_seq`, counted from `first_seq` for part 0,
    /// inside the text the digest chain covers.
    #[must_use]
    pub fn in_session(mut self, session: &str, first_seq: u64) -> Self {
        self.session = Some((session.to_string(), first_seq));
        self.size = self.empty_len(self.index);
        self
    }

    /// The part's JSON text, byte for byte what `serde_json` writes for
    /// `{"source_tx", "index", "digest_before", "records"}`: keys sorted, compact,
    /// each record exactly as given. `before` is lowercase hex and needs no
    /// escaping. Writing it directly spares re-serializing every record.
    fn part_data(&self, index: usize, chunk: &[String], before: &str) -> String {
        let records: usize = chunk.iter().map(|r| r.len() + 1).sum();
        let mut out = String::with_capacity(records + 128);
        out.push_str("{\"digest_before\":\"");
        out.push_str(before);
        out.push('"');
        if let Some((_, first)) = &self.session {
            out.push_str(",\"frame_seq\":");
            out.push_str(&(first + index as u64).to_string());
        }
        out.push_str(",\"index\":");
        out.push_str(&index.to_string());
        out.push_str(",\"records\":[");
        for (i, record) in chunk.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str(record);
        }
        out.push(']');
        if let Some((session, _)) = &self.session {
            // A session id is the hex of random bytes and needs no escaping.
            out.push_str(",\"session\":\"");
            out.push_str(session);
            out.push('"');
        }
        out.push_str(",\"source_tx\":");
        out.push_str(&self.source_tx.to_string());
        out.push('}');
        out
    }

    /// The empty part, sized with a placeholder digest of the final length,
    /// so the real part can never be larger than the one that was measured.
    fn empty_len(&self, index: usize) -> usize {
        // With a session, the frame_seq is sized at its widest (u64::MAX).
        let widest = self.session.as_ref().map_or(0, |(_, first)| {
            u64::MAX.to_string().len() - (first + index as u64).to_string().len()
        });
        self.part_data(index, &[], &"0".repeat(64)).len() + widest
    }

    /// Add one record. Returns the part this record closed, if the record did
    /// not fit beside the records already waiting.
    ///
    /// # Errors
    ///
    /// [`RecordTooLarge`] when the record alone exceeds a part.
    /// The builder is unchanged on error.
    pub fn push(&mut self, record: &Value) -> Result<Option<String>, RecordTooLarge> {
        self.push_line(record.to_string())
    }

    /// [`Self::push`] for a record already serialized as compact JSON, so a
    /// caller that also needs the line (for a digest) serializes it once.
    ///
    /// # Errors
    ///
    /// [`RecordTooLarge`] when the record alone exceeds a part.
    /// The builder is unchanged on error.
    pub fn push_line(&mut self, record: String) -> Result<Option<String>, RecordTooLarge> {
        // Sizes add exactly: an array serializes as `[`, the items joined by
        // `,`, and `]`, so a part is its empty frame plus each record plus a
        // comma.
        let text = record.len();
        let len = text + usize::from(!self.chunk.is_empty());
        let closed = if self.size + len <= self.max_len {
            self.size += len;
            None
        } else {
            // Check the next index (which may gain a digit) before closing:
            // an error cannot return the closed part to the caller.
            if self.chunk.is_empty() {
                return Err(RecordTooLarge);
            }
            let next_size = self.empty_len(self.index + 1) + text;
            if next_size > self.max_len {
                return Err(RecordTooLarge);
            }
            let part = self.close();
            self.size = next_size;
            Some(part)
        };
        self.records += 1;
        self.chunk.push(record);
        Ok(closed)
    }

    fn close(&mut self) -> String {
        let before = hex::encode(self.hasher.clone().finalize());
        let chunk = std::mem::take(&mut self.chunk);
        let data = self.part_data(self.index, &chunk, &before);
        self.hasher.update(data.as_bytes());
        self.bytes += data.len();
        self.index += 1;
        data
    }

    /// Close the last part and return it with the totals.
    #[must_use]
    pub fn finish(mut self) -> (Option<String>, PartsSummary) {
        let last = (!self.chunk.is_empty()).then(|| self.close());
        let summary = PartsSummary {
            parts: self.index,
            records: self.records,
            bytes: self.bytes,
            digest: hex::encode(self.hasher.finalize()),
        };
        (last, summary)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The former construction: parts built from `Value`s by `serde_json`.
    fn reference_parts(source_tx: i64, max_len: usize, records: &[Value]) -> Vec<String> {
        let part = |index: usize, chunk: &[Value], before: &str| {
            json!({"source_tx": source_tx, "index": index, "digest_before": before, "records": chunk})
                .to_string()
        };
        let empty = |index: usize| part(index, &[], &"0".repeat(64)).len();
        let (mut chunks, mut chunk): (Vec<Vec<Value>>, Vec<Value>) = (Vec::new(), Vec::new());
        let mut size = empty(0);
        for record in records {
            let text = record.to_string().len();
            if !chunk.is_empty() && size + text + 1 > max_len {
                chunks.push(std::mem::take(&mut chunk));
                size = empty(chunks.len());
            }
            size += text + usize::from(!chunk.is_empty());
            chunk.push(record.clone());
        }
        if !chunk.is_empty() {
            chunks.push(chunk);
        }
        let mut hasher = Sha256::new();
        chunks
            .iter()
            .enumerate()
            .map(|(index, chunk)| {
                let before = hex::encode(hasher.clone().finalize());
                let data = part(index, chunk, &before);
                hasher.update(data.as_bytes());
                data
            })
            .collect()
    }

    #[test]
    fn oversized_record_preserves_the_accepted_prefix() {
        let records = [json!({"id": 1}), json!({"id": 2}), json!({"id": 3})];
        let budget = reference_parts(7, usize::MAX, &records[..1])[0].len();
        let check = |builder: PartBuilder, mut parts: Vec<String>, accepted: &[Value]| {
            let (last, summary) = builder.finish();
            parts.extend(last);
            let expected = reference_parts(7, budget, accepted);
            assert_eq!(parts, expected);
            assert_eq!(summary.parts, expected.len());
            assert_eq!(summary.records, accepted.len());
            let data = expected.concat();
            assert_eq!(summary.bytes, data.len());
            assert_eq!(summary.digest, hex::encode(Sha256::digest(data)));
        };

        let mut builder = PartBuilder::with_max_len(7, budget);
        assert_eq!(builder.push(&records[0]), Ok(None));
        let first = builder.push(&records[1]).unwrap().unwrap();
        // One byte too large even in an otherwise empty part.
        assert_eq!(builder.push(&json!({"id": 10})), Err(RecordTooLarge));
        check(builder, vec![first], &records[..2]);

        let mut retry = PartBuilder::with_max_len(7, budget);
        let mut parts = Vec::new();
        for record in &records {
            parts.extend(retry.push(record).unwrap());
        }
        check(retry, parts, &records);
    }

    #[test]
    fn rejection_accounts_for_a_wider_next_index() {
        let row = json!({"id": 1});
        let budget = reference_parts(7, usize::MAX, std::slice::from_ref(&row))[0].len();
        let mut builder = PartBuilder::with_max_len(7, budget);
        let mut parts = Vec::new();
        let records = vec![row; 10];
        for record in &records {
            parts.extend(builder.push(record).unwrap());
        }
        assert_eq!(builder.push(&records[0]), Err(RecordTooLarge));
        let (last, summary) = builder.finish();
        parts.extend(last);
        assert_eq!(parts, reference_parts(7, budget, &records));
        assert_eq!(summary.records, records.len());
    }

    /// Writing the part text directly is byte-identical to `serde_json`'s
    /// output, for escapes, Unicode, nesting and every split point.
    #[test]
    fn direct_parts_equal_the_serde_json_parts() {
        let records: Vec<Value> = (0..40)
            .map(|i| {
                json!({
                    "entity": format!("urn:e:{i}"),
                    "value": {"base64": "AJ/u", "bytes_len": 3},
                    "note": format!("quote \" backslash \\ tab \t é ✓ {i}"),
                    "valid_to": null,
                    "tx": i,
                })
            })
            .collect();
        for max_len in [300, 500, 1_000, 10_000] {
            let mut builder = PartBuilder::with_max_len(7, max_len);
            let mut parts = Vec::new();
            for record in &records {
                parts.extend(builder.push(record).unwrap());
            }
            let (last, summary) = builder.finish();
            parts.extend(last);
            let want = reference_parts(7, max_len, &records);
            assert_eq!(parts, want, "max_len {max_len}");
            assert_eq!(summary.parts, want.len());
        }
    }

    /// A stream part also names its session and frame sequence, still exactly
    /// as `serde_json` writes it, and never larger than the budget.
    #[test]
    fn session_parts_equal_the_serde_json_parts_and_fit() {
        let records: Vec<Value> = (0..30)
            .map(|i| json!({"entity": format!("urn:e:{i}"), "note": "é ✓ \"q\"", "tx": 3}))
            .collect();
        for (max_len, first) in [(400, 9), (400, 99_999), (2_000, 5)] {
            let mut builder = PartBuilder::with_max_len(3, max_len).in_session("ab12", first);
            let mut parts = Vec::new();
            for record in &records {
                parts.extend(builder.push(record).unwrap());
            }
            parts.extend(builder.finish().0);
            assert!(parts.len() > 1 || max_len == 2_000);
            for (index, part) in parts.iter().enumerate() {
                assert!(part.len() <= max_len, "{} > {max_len}", part.len());
                let value: Value = serde_json::from_str(part).unwrap();
                assert_eq!(value.to_string(), *part);
                assert_eq!(value["frame_seq"], json!(first + index as u64));
                assert_eq!(value["session"], json!("ab12"));
            }
        }
    }
}
