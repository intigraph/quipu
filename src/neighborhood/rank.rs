//! Both retrievers consume the same walk result inside the read transaction.
use super::{Result, Snapshot, Store, Value};
use crate::{lexical::KeywordBound, mcp::tools::search_fusion::fuse};
use serde_json::json;
use std::collections::BTreeSet;

pub(super) fn rank(
    store: &Store,
    snapshot: &Snapshot<'_>,
    eligible: &BTreeSet<i64>,
) -> Result<(Vec<Value>, Option<KeywordBound>)> {
    let request = &snapshot.plan.request;
    let limit = (4 * request.limit)
        .min(1000)
        .min(store.search_config().max_limit);
    let (lexical, bound) =
        store.neighborhood_keyword(&request.query, eligible, snapshot.valid_at, limit)?;
    let semantic: Vec<_> = store
        .neighborhood_vectors(&snapshot.plan.vector, eligible, snapshot.valid_at, limit)?
        .into_iter()
        .map(|(iri, m)| {
            json!({
                "entity":iri,"score":m.score,"similarity":m.score,"text":m.text,
                "valid_from":m.valid_from,"valid_to":m.valid_to,
                "semantic_source":{"entity":iri,"graph":crate::schema::ROOT_GRAPH_IRI,
                    "valid_from":m.valid_from,"valid_to":m.valid_to,"text":m.text}
            })
        })
        .collect();
    let mut rows = fuse(
        &semantic,
        &lexical,
        (request.alpha, &request.fusion, request.rrf_k),
        request.limit,
        &json!({"query":request.query,"graph":request.graph}),
        request.explain,
    );
    for row in &mut rows {
        row["graph"] = json!(request.graph);
        row["source"] = json!("knowledge");
        for key in ["keyword_source", "semantic_source"] {
            if let Some(source) = row.as_object_mut().unwrap().remove(key)
                && request.explain
            {
                row["explain"][key] = source;
            }
        }
        if request.explain {
            row["explain"]["branch_limit"] = json!(limit);
        }
    }
    Ok((rows, bound))
}
