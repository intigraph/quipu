//! `GET /changes`: pages under a row and byte budget.
//!
//! A page ends before the transaction that would pass the budget, so a reader
//! from an old cursor takes more pages instead of more memory. One transaction
//! over the whole budget is answered as the same page, sent while it is read:
//! the server holds one batch of it, and no connection or snapshot while the
//! client is slow. If it cannot be finished the body breaks off, which every
//! HTTP client reports, so a cut page is never mistaken for a whole one.

use axum::{
    body::{Body, Bytes},
    extract::{Query, State},
    http::{HeaderMap, header},
    response::{IntoResponse, Response},
};
use futures::stream::unfold;
use quipu::store::changes::{
    BoundedPage, Capture, PageBudget, PageScope, TermScope, TxReader, member::MemberSpec,
};
use serde_json::Value as JsonValue;

use super::{ChangeParams, StoreTiming, term_ids};
use crate::{
    SharedStore,
    base::{AppError, blocking},
    protection,
};

/// What one change read found.
pub(crate) enum ChangesRead {
    /// A page, whole.
    Page(JsonValue),
    /// The next transaction alone is over the page budget.
    Oversized(Box<Oversized>),
}

/// One transaction over the page budget, read batch by batch.
pub(crate) struct Oversized {
    store: SharedStore,
    client: String,
    /// The page without its records.
    pub(crate) page: JsonValue,
    reader: TxReader,
    local: protection::LocalRecords,
}

/// GET /changes — pull fact-level change records in commit order.
///
/// The page's `next_tx` is the cursor for the next call; `watermark_tx` /
/// `watermark_timestamp` distinguish an idle store from a broken feed. Per
/// entity, records arrive in commit order; across entities there is no
/// ordering promise. See `store::changes` for the full contract.
pub(crate) async fn changes_get(
    State(store): State<SharedStore>,
    headers: HeaderMap,
    Query(p): Query<ChangeParams>,
) -> Result<Response, AppError> {
    Ok(match changes_read(&store, headers, p, None).await? {
        ChangesRead::Page(mut page) => {
            protection::local_changes(&store, &mut page);
            axum::Json(page).into_response()
        }
        ChangesRead::Oversized(tx) => tx.into_response(),
    })
}

/// One change page, before the local-graph selection.
///
/// Catch-up may scan from a proven floor, but boundaries validate the original
/// `delivered` cursor as well. That argument is internal, never a query option.
pub(crate) async fn changes_read(
    shared: &SharedStore,
    headers: HeaderMap,
    p: ChangeParams,
    delivered: Option<i64>,
) -> Result<ChangesRead, AppError> {
    let split = shared.local_catalog.get().is_some();
    let client = crate::query_usage::client(&headers);
    let pooled = shared.clone();
    let caller = client.clone();
    let page = blocking(move || {
        // READ POOL, not the writer . Every call below is a
        // SELECT; on the writer mutex each poll of the feed serialised against
        // every write in the store, and a reactor polling it is the heaviest
        // steady reader it has.
        let waiting = std::time::Instant::now();
        let store = pooled.read();
        let _timing = StoreTiming::acquired(caller, "/changes", waiting.elapsed());
        let capture = match p.capture.as_deref() {
            None => Capture::NewValues,
            Some(name) => Capture::parse(name).ok_or_else(|| {
                quipu::Error::InvalidValue(format!(
                    "capture must be new_values, old_and_new_values, or new_row; got {name:?}"
                ))
            })?,
        };
        let graph =
            match p.graph.as_deref() {
                None => None,
                Some("ROOT" | quipu::schema::ROOT_GRAPH_IRI) if split => Some(0),
                Some(iri) => Some(store.lookup(iri)?.ok_or_else(|| {
                    quipu::Error::InvalidValue(format!("unknown graph IRI: {iri}"))
                })?),
            };
        let mut scope = PageScope {
            capture,
            graph,
            terms: TermScope {
                attributes: term_ids(&store, p.predicate.as_deref(), "predicate")?,
                entities: term_ids(&store, p.subject.as_deref(), "subject")?,
            },
            member: None,
        };
        let limit = usize::try_from(p.limit.unwrap_or(100).clamp(1, 10_000)).unwrap_or(100);
        let since = p.since.unwrap_or(0);
        if let Some(text) = p.member.as_deref() {
            scope.member = store.member_condition(&MemberSpec::parse(text)?)?;
            if scope.member.is_none() {
                // A predicate or IRI value the store has never seen: no subject
                // satisfies the condition, so nothing matches.
                scope.terms = TermScope {
                    attributes: Some(Vec::new()),
                    entities: None,
                };
            }
        }
        Ok(store.with_change_snapshot(|store| {
            if let Some(delivered) = delivered {
                store.check_member_migration_boundary(
                    delivered,
                    since,
                    graph.as_ref().map(std::slice::from_ref),
                )?;
            }
            store.changes_page(since, limit, &scope, PageBudget::default())
        })?)
    })
    .await?;
    Ok(match page {
        BoundedPage::Page(page) => ChangesRead::Page(page.to_json()),
        BoundedPage::Oversized(tx) => ChangesRead::Oversized(Box::new(Oversized {
            store: shared.clone(),
            client,
            page: tx.page.to_json(),
            reader: tx.reader,
            local: protection::LocalRecords::default(),
        })),
    })
}

impl Oversized {
    /// The same transaction again, from its first record.
    pub(crate) fn restarted(&self, reader: TxReader) -> Self {
        Self {
            store: self.store.clone(),
            client: self.client.clone(),
            page: self.page.clone(),
            reader,
            local: protection::LocalRecords::default(),
        }
    }

    /// The reader where it stands, to [`Oversized::restarted`] from later.
    pub(crate) fn reader(&self) -> TxReader {
        self.reader.clone()
    }

    /// The next records, or `None` after the last. Each batch takes a pooled
    /// reader for itself only. A batch may be empty.
    pub(crate) async fn next(&mut self) -> Result<Option<Vec<JsonValue>>, AppError> {
        if self.reader.is_done() {
            return Ok(None);
        }
        let (pooled, client, mut reader) =
            (self.store.clone(), self.client.clone(), self.reader.clone());
        let (reader, records) = blocking(move || {
            let waiting = std::time::Instant::now();
            let store = pooled.read();
            let _timing = StoreTiming::acquired(client, "/changes", waiting.elapsed());
            let records = reader.next_batch(&store)?;
            Ok((reader, records))
        })
        .await?;
        self.reader = reader;
        Ok(records.map(|mut records| {
            self.local.retain(&self.store, &mut records);
            records
        }))
    }

    /// The page as [`axum::Json`] would write it, sent while it is read.
    fn into_response(mut self) -> Response {
        protection::local_changes(&self.store, &mut self.page);
        let text = self.page.to_string();
        // Quotes inside a JSON string are escaped, so only the key matches.
        let (head, tail) = text
            .split_once("\"records\":[]")
            .expect("an oversized page has an empty records list");
        let (head, tail) = (format!("{head}\"records\":["), format!("]{tail}"));
        // `separator` is empty until the first record has been sent.
        let state = Some((self, Some(head), tail, ""));
        let body = unfold(state, |state| async move {
            let (mut tx, head, tail, mut separator) = state?;
            if let Some(head) = head {
                return Some((Ok(Bytes::from(head)), Some((tx, None, tail, separator))));
            }
            loop {
                match tx.next().await {
                    Ok(Some(records)) if records.is_empty() => {}
                    Ok(Some(records)) => {
                        let mut text = String::new();
                        for record in &records {
                            text.push_str(separator);
                            text.push_str(&record.to_string());
                            separator = ",";
                        }
                        return Some((Ok(Bytes::from(text)), Some((tx, None, tail, separator))));
                    }
                    Ok(None) => return Some((Ok(Bytes::from(tail)), None)),
                    Err(error) => {
                        let reason = error.to_string();
                        eprintln!(
                            "{} GET /changes: transaction {} broke off: {reason}",
                            quipu::time::now_iso(),
                            tx.page["next_tx"]
                        );
                        return Some((Err(std::io::Error::other(reason)), None));
                    }
                }
            }
        });
        (
            [(header::CONTENT_TYPE, "application/json")],
            Body::from_stream(body),
        )
            .into_response()
    }
}

/// What a client reads from [`changes_get`].
#[cfg(test)]
pub(crate) async fn changes_body(
    store: &SharedStore,
    headers: HeaderMap,
    p: JsonValue,
) -> JsonValue {
    let p = serde_json::from_value(p).unwrap();
    let response = changes_get(State(store.clone()), headers, Query(p))
        .await
        .unwrap();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[cfg(test)]
#[path = "feed_page_tests.rs"]
pub(crate) mod tests;
