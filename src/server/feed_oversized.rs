//! The frames of one transaction over the page budget.
//!
//! [`chunk_transaction`](super::chunk_transaction) splits a transaction it
//! holds. This sends the same frames for one that is never held: `begin` states
//! the digest and totals of every part, so the transaction is read once to
//! measure it and again to send it, one batch at a time.

use std::collections::VecDeque;

use quipu::feed_parts::{PartBuilder, PartsSummary, RecordTooLarge};
use serde_json::Value;

use super::feed_frame::{begin_frame, commit_frame, part_frame, too_large_frame};
use super::{FeedFrame, feed::Oversized};
use crate::base::AppError;

pub(crate) struct OversizedFrames {
    tx: Oversized,
    next: i64,
    /// What `begin` promised.
    summary: PartsSummary,
    commit: FeedFrame,
    /// `None` once the last part is built.
    builder: Option<PartBuilder>,
    ready: VecDeque<FeedFrame>,
}

/// The frame that ends a stream whose store read failed. The cursor stays at
/// the last delivered id.
pub(crate) fn read_refused(error: &AppError) -> FeedFrame {
    match error.member_boundary_refusal() {
        Some(body) => FeedFrame::error(&body.to_string()),
        None => FeedFrame::error("feed read refused; reconnect from last applied cursor"),
    }
}

impl OversizedFrames {
    /// Measure `tx`, the transaction `next` of `page`, and return its `begin`
    /// frame with the frames after it. `None` when no record of it is for this
    /// reader; `Err` is the frame that ends the stream.
    pub(crate) async fn open(
        mut tx: Oversized,
        page: &Value,
        next: i64,
    ) -> Result<Option<(FeedFrame, Self)>, FeedFrame> {
        let first = tx.reader();
        let mut builder = PartBuilder::new(next);
        while let Some(records) = tx.next().await.map_err(|e| read_refused(&e))? {
            for record in &records {
                // Only the digest and totals are wanted: drop each part.
                builder
                    .push(record)
                    .map_err(|RecordTooLarge| too_large_frame(next))?;
            }
        }
        let (_, summary) = builder.finish();
        if summary.records == 0 {
            return Ok(None);
        }
        let begin = begin_frame(page, next, &summary);
        let frames = Self {
            tx: tx.restarted(first),
            next,
            commit: commit_frame(page, next, &summary),
            summary,
            builder: Some(PartBuilder::new(next)),
            ready: VecDeque::new(),
        };
        Ok(Some((begin, frames)))
    }

    /// The next frame, or `None` after the commit barrier. `Err` is the frame
    /// that ends the stream before it.
    pub(crate) async fn next(&mut self) -> Result<Option<FeedFrame>, FeedFrame> {
        while self.ready.is_empty() {
            let Some(builder) = &mut self.builder else {
                return Ok(None);
            };
            if let Some(records) = self.tx.next().await.map_err(|e| read_refused(&e))? {
                for record in &records {
                    let closed = builder
                        .push(record)
                        .map_err(|RecordTooLarge| too_large_frame(self.next))?;
                    self.ready.extend(closed.map(part_frame));
                }
            } else if let Some(builder) = self.builder.take() {
                let (last, summary) = builder.finish();
                if summary != self.summary {
                    return Err(FeedFrame::error(
                        "the transaction read differently the second time; \
                         reconnect from last applied cursor",
                    ));
                }
                self.ready.extend(last.map(part_frame));
                self.ready.push_back(self.commit.clone());
            }
        }
        Ok(self.ready.pop_front())
    }
}
