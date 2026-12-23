//! Global competition ranks over the bounded rows returned by the shards.
use super::*;
use std::collections::BTreeSet;

fn tokens(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
}

// Independent FTS files have different document frequencies and average
// lengths. Compare the winning texts without consulting either index again.
fn overlap(query: &BTreeSet<&str>, text: &str) -> f64 {
    let text = text.to_lowercase();
    let mut matched = BTreeSet::new();
    let mut count = 0;
    for token in tokens(&text) {
        count += 1;
        if query.contains(token) {
            matched.insert(token);
        }
    }
    let hits = matched.len() as f64;
    hits + hits / (count as f64 + 1.0)
}

fn ranks(scores: impl Iterator<Item = Option<f64>>) -> Vec<usize> {
    let mut ranked = Vec::new();
    let mut result = Vec::new();
    for (i, score) in scores.enumerate() {
        result.push(usize::MAX);
        if let Some(score) = score {
            ranked.push((i, score));
        }
    }
    ranked.sort_unstable_by(|a, b| b.1.total_cmp(&a.1));
    let mut previous = None;
    let mut rank = 0;
    for (index, (i, score)) in ranked.into_iter().enumerate() {
        if previous != Some(score) {
            rank = index + 1;
            previous = Some(score);
        }
        result[i] = rank;
    }
    result
}

pub(super) fn fuse(
    hits: &mut [((String, String), Hit)],
    input: &Value,
    k: f64,
    alpha: f64,
    shared_index: bool,
) {
    let query = input["query"].as_str().unwrap_or_default().to_lowercase();
    let terms = tokens(&query).collect();
    let semantic = ranks(hits.iter().map(|(_, hit)| hit.row["similarity"].as_f64()));
    let keyword = ranks(hits.iter().map(|(_, hit)| {
        let row = &hit.row;
        if row["ranking_reason"] == "literal_substring" {
            return Some(overlap(&terms, row["text"].as_str().unwrap_or_default()));
        }
        let bm25 = row["bm25"].as_f64()?;
        Some(if shared_index {
            -bm25
        } else {
            overlap(&terms, row["text"].as_str().unwrap_or_default())
        })
    }));
    let contribution = |rank| {
        if rank == usize::MAX {
            0.0
        } else {
            1.0 / (k + rank as f64)
        }
    };
    for ((_, hit), (s, w)) in hits.iter_mut().zip(semantic.into_iter().zip(keyword)) {
        hit.rrf = alpha * contribution(s) + (1.0 - alpha) * contribution(w);
        hit.ranks = (s, w);
    }
}
