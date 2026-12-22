//! Project a closed set of references from admitted rows only. An evidence
//! entry never links back to other rows that happened to use the same fact.
use super::*;
use std::collections::BTreeSet;

const INVALID: &str = "UNKNOWN: incomplete neighborhood evidence";

fn keys(value: &Value) -> Option<BTreeSet<&str>> {
    let refs = value.as_array()?;
    if refs.is_empty() {
        return None;
    }
    refs.iter()
        .map(|v| {
            let key = v.as_str()?;
            let hash = key.strip_prefix("f:")?;
            (hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())).then_some(key)
        })
        .collect()
}

fn references(row: &Value, expanded: bool) -> Option<BTreeSet<&str>> {
    let mut refs = keys(&row["support"])?;
    if !expanded {
        return row.get("explain").is_none().then_some(refs);
    }
    let ex = &row["explain"];
    let mut branches = BTreeSet::new();
    for (rank, source) in [
        ("semantic_rank", "semantic_source"),
        ("keyword_rank", "keyword_source"),
    ] {
        if ex[rank].is_number() {
            branches.extend(keys(&ex[source]["support"])?);
        }
    }
    if refs != branches {
        return None;
    }
    refs.insert(ex["seed_fact"].as_str()?);
    for step in ex["path"].as_array()?.iter().chain(ex.get("type_proof")) {
        refs.insert(step["fact"].as_str()?);
        for a in step["axioms"].as_array()? {
            refs.insert(a.as_str()?);
        }
    }
    Some(refs)
}

pub(super) fn project(
    response: &Value,
    rows: &[Value],
    view: &mut Value,
) -> Result<(), &'static str> {
    let meta = &response["neighborhood"];
    if meta["scope"] != "strict"
        || response["ranking"] != "hybrid"
        || response["context"]["admission"] != "hybrid-ranked-terms/v1"
        || response["context"]["admitted_count"] != rows.len()
        || (!rows.is_empty()
            && (meta["status"] != "ok"
                || meta["truncated"] != false
                || rows[0]["fusion_rank"] != 1))
    {
        return Err(INVALID);
    }
    let expanded = response.get("evidence").is_some();
    let mut selected = serde_json::Map::new();
    for row in rows {
        if row["graph"] != crate::schema::ROOT_GRAPH_IRI {
            return Err(INVALID);
        }
        for key in references(row, expanded).ok_or(INVALID)? {
            if expanded {
                let entry = response["evidence"].get(key).ok_or(INVALID)?;
                if crate::neighborhood::evidence_key(entry) != key
                    || (key.starts_with("f:") && entry["graph"] != crate::schema::ROOT_GRAPH_IRI)
                {
                    return Err(INVALID);
                }
                selected.insert(key.to_owned(), entry.clone());
            }
        }
    }
    if expanded {
        view["evidence"] = Value::Object(selected);
        view["replay"] = response["replay"].clone();
    }
    view["neighborhood"] = meta.clone();
    Ok(())
}
