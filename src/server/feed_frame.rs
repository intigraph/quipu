//! One feed frame, independent of transport, and the split of a transaction
//! too large for one frame into begin, part and commit frames.

use std::collections::VecDeque;

use axum::response::sse::Event;
use quipu::feed_parts::{PartBuilder, PartsSummary, RecordTooLarge};
use serde_json::{Value, json};

/// One feed frame, independent of transport: the event name, the cursor id
/// it acknowledges (if any) and its data, byte-for-byte as sent. SSE builds an
/// `Event` from it only at the edge, so another transport can send the same
/// frames and digests unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FeedFrame {
    pub(crate) event: &'static str,
    pub(crate) id: Option<i64>,
    pub(crate) data: String,
}

impl FeedFrame {
    /// A `quipu.error` frame: the subscription ends after it.
    pub(crate) fn error(message: &str) -> Self {
        Self {
            event: "quipu.error",
            id: None,
            data: message.to_string(),
        }
    }

    pub(crate) fn into_sse(self) -> Event {
        let event = Event::default().event(self.event);
        let event = match self.id {
            Some(id) => event.id(id.to_string()),
            None => event,
        };
        event.data(self.data)
    }
}

/// Split one change page (a single transaction) that exceeds the frame budget
/// into `quipu.changes.begin`, numbered `quipu.changes.part` frames and a
/// `quipu.changes.commit` barrier (local-sync-mode.md §6, F6).
///
/// Only the barrier carries the SSE id, so `Last-Event-ID` never lands inside a
/// transaction: a consumer that disconnects mid-transaction resumes from the
/// previous one and replays this transaction from its first part. `digest` is
/// SHA-256 over the concatenated `data` of every part, in order, exactly as
/// sent. Each part's `digest_before` is the same hash over the parts before it,
/// so a consumer can check the stream as it arrives without a part hashing
/// itself.
/// Before this, an oversized transaction ended the stream without advancing
/// the cursor, and every reconnect hit the same dead end.
///
/// A single record larger than a frame cannot be split; it is refused with
/// `quipu.changes.tx_too_large` and the cursor is not advanced.
pub(crate) fn chunk_transaction(page: &Value, next: i64) -> Result<VecDeque<FeedFrame>, FeedFrame> {
    let records = page
        .get("records")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut builder = PartBuilder::new(next);
    let mut parts = Vec::new();
    for record in records {
        match builder.push(&record) {
            Ok(closed) => parts.extend(closed),
            Err(RecordTooLarge) => return Err(too_large_frame(next)),
        }
    }
    let (last, summary) = builder.finish();
    parts.extend(last);
    let mut frames = VecDeque::from([begin_frame(page, next, &summary)]);
    frames.extend(parts.into_iter().map(part_frame));
    frames.push_back(commit_frame(page, next, &summary));
    Ok(frames)
}

/// The refusal of a transaction holding a record no frame can carry.
pub(crate) fn too_large_frame(next: i64) -> FeedFrame {
    FeedFrame {
        event: "quipu.changes.tx_too_large",
        id: None,
        data: json!({
            "source_tx": next,
            "reason": "one record exceeds the transport frame budget; cursor not advanced",
        })
        .to_string(),
    }
}

pub(crate) fn begin_frame(page: &Value, next: i64, summary: &PartsSummary) -> FeedFrame {
    FeedFrame {
        event: "quipu.changes.begin",
        id: None,
        data: json!({
            "source_tx": next,
            "parts": summary.parts,
            "records": summary.records,
            "bytes": summary.bytes,
            "digest": summary.digest,
            "since": page.get("since").cloned().unwrap_or(Value::Null),
            "source": page.get("source").cloned().unwrap_or(Value::Null),
        })
        .to_string(),
    }
}

pub(crate) fn part_frame(data: String) -> FeedFrame {
    FeedFrame {
        event: "quipu.changes.part",
        id: None,
        data,
    }
}

pub(crate) fn commit_frame(page: &Value, next: i64, summary: &PartsSummary) -> FeedFrame {
    let mut commit = json!({
        "source_tx": next,
        "parts": summary.parts,
        "records": summary.records,
        "digest": summary.digest,
    });
    // `source` names the store and log epoch, so a follower can epoch-check a
    // chunked transaction exactly as it checks a whole page (F5).
    for key in [
        "since",
        "next_tx",
        "watermark_tx",
        "watermark_timestamp",
        "capture",
        "source",
    ] {
        commit[key] = page.get(key).cloned().unwrap_or(Value::Null);
    }
    FeedFrame {
        event: "quipu.changes.commit",
        id: Some(next),
        data: commit.to_string(),
    }
}
