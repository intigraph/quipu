//! Both retrievers consume the same walk result inside the read transaction.
use super::{Result, Snapshot, Store, Value};
use crate::{lexical::KeywordBound, mcp::tools::search_fusion::fuse};
use serde_json::json;
use std::collections::BTreeSet;

pub(super) struct Ranked {
    pub rows: Vec<Value>,
    pub bound: Option<KeywordBound>,
    pub limit: usize,
    pub lexical_cutoff: bool,
    pub vector_cutoff: bool,
}

pub(super) fn rank(
    store: &Store,
    snapshot: &Snapshot<'_>,
    eligible: &BTreeSet<i64>,
) -> Result<Ranked> {
    let request = &snapshot.plan.request;
    let limit = (4 * request.limit)
        .min(1000)
        .min(store.search_config().max_limit);
    let (mut lexical, bound) =
        store.neighborhood_keyword(&request.query, eligible, snapshot.valid_at, limit + 1)?;
    let mut semantic: Vec<_> = store
        .neighborhood_vectors(
            &snapshot.plan.vector,
            eligible,
            snapshot.valid_at,
            limit + 1,
        )?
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
    let lexical_cutoff = lexical.len() > limit;
    let vector_cutoff = semantic.len() > limit;
    lexical.truncate(limit);
    semantic.truncate(limit);
    let mut rows = fuse(
        &semantic,
        &lexical,
        (request.alpha, &request.fusion, request.rrf_k),
        request.limit,
        &json!({"query":request.query,"graph":request.graph}),
        true,
    );
    for row in &mut rows {
        row["graph"] = json!(request.graph);
        row["source"] = json!("knowledge");
        for key in ["keyword_source", "semantic_source"] {
            if let Some(source) = row.as_object_mut().unwrap().remove(key) {
                row["explain"][key] = source;
            }
        }
        if request.explain {
            row["explain"]["branch_limit"] = json!(limit);
        }
    }
    Ok(Ranked {
        rows,
        bound,
        limit,
        lexical_cutoff,
        vector_cutoff,
    })
}
