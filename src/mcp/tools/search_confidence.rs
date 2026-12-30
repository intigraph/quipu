//! Context admission is separate from ranking. Candidates remain diagnostic;
//! agent-facing consumers use only `context_results` when admission succeeds.
use std::collections::BTreeSet;

use serde_json::{Value, json};

use crate::{Error, Result};

const DEFAULT_FLOOR: f64 = 0.52;

/// Lowest declared floor any context consumer projects. REST may run a lower
/// diagnostic floor, but MCP projection and outcome accounting report such a
/// response as UNKNOWN, so MCP requests refuse it before dispatch.
pub(crate) const MIN_PROJECTED_FLOOR: f64 = DEFAULT_FLOOR;

/// The declared floor when a consumer may trust it, else `None` (UNKNOWN).
pub(crate) fn projectable_floor(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .filter(|f| f.is_finite() && (MIN_PROJECTED_FLOOR..=1.0).contains(f))
}
const MIN_COVERAGE: f64 = 0.5;
const HYBRID_RULE: &str = "hybrid-ranked-terms/v1";
/// Keyword-only results always require lexical corroboration.
const KEYWORD_RULE: &str = "keyword-ranked-terms/v1";
const PARALLEL_RULE: &str = "parallel-ranked-evidence/v1";
const HYBRID_RANK_LIMIT: u64 = 20;
/// Long natural-language questions need corroboration, not half the sentence.
/// Without this cap a nine-term question rejected a 0.745-similarity row that
/// held the subject and three other terms (aegis-k4uz). Queries of up to six
/// terms keep the plain `MIN_COVERAGE` fraction exactly.
const MAX_REQUIRED_TERMS: usize = 3;

/// Distinct query terms a row must contain: `ceil(MIN_COVERAGE * n)`, capped.
/// Integer form of the 0.5 fraction; a test pins the equivalence.
fn required_terms(n: usize) -> usize {
    n.div_ceil(2).min(MAX_REQUIRED_TERMS)
}
const STOP: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "by", "did", "do", "does", "for", "from", "how",
    "i", "in", "is", "it", "me", "of", "on", "or", "please", "show", "tell", "that", "the", "this",
    "to", "was", "were", "what", "when", "where", "which", "who", "why", "with",
];

pub(crate) struct Policy {
    floor: f64,
}

/// Which row decides admission, and what counts as the query subject.
/// Production serves [`Variant::SERVED`]; the other values exist so a judged
/// replay can measure a proposed rule against the served one on identical
/// captured candidates before anyone ships it (docs/search-evaluation.md).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Variant {
    /// 1: the top row alone decides. N > 1: the first row within the top N
    /// that passes every rule decides.
    pub(crate) decide_within: usize,
    pub(crate) subject: Subject,
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) enum Subject {
    /// The first non-stop query term must appear in the row.
    FirstTerm,
    /// No positional subject; the term-coverage requirement alone applies.
    Coverage,
}

impl Variant {
    pub(crate) const SERVED: Self = Self {
        decide_within: 1,
        subject: Subject::FirstTerm,
    };
}

impl Policy {
    pub(crate) fn parse(input: &Value) -> Result<Self> {
        let floor = input
            .get("context_similarity_floor")
            .map_or(Some(DEFAULT_FLOOR), Value::as_f64)
            .filter(|f| f.is_finite() && (0.0..=1.0).contains(f))
            .ok_or_else(|| {
                Error::InvalidValue("context_similarity_floor must be finite and in [0,1]".into())
            })?;
        Ok(Self { floor })
    }

    pub(crate) fn annotate(&self, input: &Value, response: &mut Value) -> Result<()> {
        self.annotate_with(input, response, Variant::SERVED)
    }

    pub(super) fn annotate_with(
        &self,
        input: &Value,
        response: &mut Value,
        variant: Variant,
    ) -> Result<()> {
        let query = input["query"].as_str().unwrap_or("");
        let rows = response["results"].as_array().cloned().ok_or_else(|| {
            Error::InvalidValue("search response results must be an array".into())
        })?;
        let terms = if query.len() <= 4096 {
            query_terms(query)
        } else {
            Vec::new()
        };
        let identifiers = if query.len() <= 4096 {
            identifiers(query)
        } else {
            Vec::new()
        };
        let rule = if response["shard_fusion"] == "rrf" {
            Some(PARALLEL_RULE)
        } else {
            match response["ranking"].as_str() {
                Some("hybrid") => Some(HYBRID_RULE),
                Some("keyword") => Some(KEYWORD_RULE),
                _ => None,
            }
        };
        let evaluations: Vec<_> = rows
            .iter()
            .map(|row| self.evaluate_with(row, &terms, &identifiers, rule, variant.subject))
            .collect();
        // Served: a lower-ranked coincidence cannot overrule an uncorroborated
        // top hit. A wider `decide_within` is measured offline, never served.
        // A row placed first by its exact name does not have to be near the
        // query in meaning. If it is not enough on its own, the first row in
        // ranked order decides, as it does without the name rule.
        let first = rows
            .iter()
            .zip(&evaluations)
            .position(|(row, e)| row["exact_name"].is_null() || e.reason == "sufficient_context")
            .unwrap_or(0);
        let evaluated = evaluations.get(first..).unwrap_or_default();
        let decisive = evaluated
            .iter()
            .take(variant.decide_within.max(1))
            .find(|e| e.reason == "sufficient_context")
            .or(evaluated.first());
        let reason = if query.len() > 4096 {
            "query_too_long"
        } else if terms.is_empty() {
            "query_terms_unavailable"
        } else if rows.is_empty() {
            "no_candidates"
        } else {
            match decisive.map_or("no_candidates", |e| e.reason) {
                "below_similarity_floor"
                    if evaluations
                        .iter()
                        .all(|e| e.reason == "below_similarity_floor") =>
                {
                    "no_result_above_floor"
                }
                "below_similarity_floor" => "top_result_below_floor",
                reason => reason,
            }
        };
        let available = reason == "sufficient_context";
        let accepted: Vec<_> = rows
            .iter()
            .zip(&evaluations)
            .filter(|(_, eval)| available && eval.reason == "sufficient_context")
            .map(|(row, _)| row.clone())
            .collect();
        response["insufficient_context"] = json!(!available);
        response["context_results"] = json!(accepted);
        response["context"] = json!({
            "contract":"quipu-context/v1",
            "outcome":if available {"CONTEXT"} else {"NO CONTEXT"},
            "reason":reason,
            "similarity_floor":self.floor,
            "minimum_term_coverage":MIN_COVERAGE,
            "subject_term":terms.first(),
            "required_identifiers":identifiers,
            "top_term_coverage":evaluations.first().map(|e|e.coverage),
            "candidate_count":rows.len(),
            "admitted_count":accepted.len(),
        });
        if let Some(rule) = rule {
            response["context"]["admission"] = json!(rule);
            response["context"]["fusion_rank_limit"] = json!(HYBRID_RANK_LIMIT);
            response["context"]["query_terms"] = json!(terms);
        }
        Ok(())
    }

    fn evaluate(
        &self,
        row: &Value,
        terms: &[String],
        identifiers: &[String],
        rule: Option<&str>,
    ) -> Evaluation {
        self.evaluate_with(row, terms, identifiers, rule, Subject::FirstTerm)
    }

    fn evaluate_with(
        &self,
        row: &Value,
        terms: &[String],
        identifiers: &[String],
        rule: Option<&str>,
        subject: Subject,
    ) -> Evaluation {
        let similarity = cosine(row, rule);
        let semantic = similarity.is_some_and(|s| s >= self.floor);
        let text = row_text(row);
        let words: BTreeSet<_> = words(&text).into_iter().collect();
        let covered = terms.iter().filter(|term| words.contains(*term)).count();
        let coverage = if terms.is_empty() {
            0.0
        } else {
            covered as f64 / terms.len() as f64
        };
        let reason = match similarity {
            _ if rule == Some(PARALLEL_RULE) && !valid_parallel_evidence(row, semantic) => {
                "invalid_parallel_rank_or_evidence"
            }
            _ if rule == Some(HYBRID_RULE) && !valid_fused_score(row) => {
                "invalid_fused_rank_or_score"
            }
            _ if rule == Some(KEYWORD_RULE) && !valid_keyword_score(row) => {
                "invalid_keyword_rank_or_score"
            }
            None if rule.is_none() => "similarity_unavailable",
            Some(s) if rule.is_none() && s < self.floor => "below_similarity_floor",
            _ if !semantic
                && subject == Subject::FirstTerm
                && !terms.first().is_some_and(|term| words.contains(term)) =>
            {
                "subject_not_covered"
            }
            _ if !identifiers.iter().all(|id| exact_identifier(&text, id)) => {
                "identifier_not_covered"
            }
            _ if !semantic && covered < required_terms(terms.len()) => "insufficient_term_coverage",
            _ => "sufficient_context",
        };
        Evaluation { reason, coverage }
    }
}

/// Fusion preserves the semantic leg in `similarity`, even when a keyword
/// literal supplies the snippet. Neither `score` nor `evidence_score` is a cosine.
fn cosine(row: &Value, rule: Option<&str>) -> Option<f64> {
    if rule == Some(KEYWORD_RULE) || row["evidence_mode"] == "lexical" {
        return None;
    }
    match row["ranking_reason"].as_str() {
        Some("hybrid") if matches!(rule, Some(HYBRID_RULE | PARALLEL_RULE)) => {}
        Some("semantic" | "contentless_artifact") | None => {}
        _ => return None,
    }
    row["similarity"]
        .as_f64()
        .filter(|s| (-1.0..=1.0).contains(s))
}

fn valid_fused_score(row: &Value) -> bool {
    row["ranking_reason"] == "hybrid"
        && row["fusion_rank"]
            .as_u64()
            .is_some_and(|rank| (1..=HYBRID_RANK_LIMIT).contains(&rank))
        && row["score"]
            .as_f64()
            .is_some_and(|score| score.is_finite() && score > 0.0 && score <= 1.0)
}

fn valid_keyword_score(row: &Value) -> bool {
    row["ranking_reason"] == "keyword"
        && row["keyword_rank"]
            .as_u64()
            .is_some_and(|rank| (1..=HYBRID_RANK_LIMIT).contains(&rank))
        && row["score"]
            .as_f64()
            .is_some_and(|score| score.is_finite() && score >= 0.0)
}

fn valid_parallel_evidence(row: &Value, semantic: bool) -> bool {
    let mut evidence = row.clone();
    evidence["score"] = row["evidence_score"].clone();
    row["shard_rank"]
        .as_u64()
        .is_some_and(|rank| (1..=HYBRID_RANK_LIMIT).contains(&rank))
        && match row["ranking_reason"].as_str() {
            Some("keyword") => valid_keyword_score(&evidence),
            Some("hybrid") => valid_fused_score(&evidence),
            Some("literal_substring") => {
                row["evidence_mode"] == "lexical" && row.get("similarity").is_none()
            }
            _ => semantic,
        }
}

/// Shared admission validation for projection and logical outcome accounting.
pub(crate) fn valid_admitted_row(context: &Value, row: &Value) -> bool {
    let Some(floor) = projectable_floor(&context["similarity_floor"]) else {
        return false;
    };
    if context.get("admission").is_some() {
        let Some(rule) = [HYBRID_RULE, KEYWORD_RULE, PARALLEL_RULE]
            .into_iter()
            .find(|rule| context["admission"] == *rule)
        else {
            return false;
        };
        if context["fusion_rank_limit"] != HYBRID_RANK_LIMIT {
            return false;
        }
        let strings = |value: &Value| -> Option<Vec<String>> {
            value
                .as_array()?
                .iter()
                .map(|v| v.as_str().map(str::to_owned))
                .collect()
        };
        let (Some(terms), Some(ids)) = (
            strings(&context["query_terms"]),
            strings(&context["required_identifiers"]),
        ) else {
            return false;
        };
        return !terms.is_empty()
            && Policy { floor }
                .evaluate(row, &terms, &ids, Some(rule))
                .reason
                == "sufficient_context";
    }
    if !cosine(row, None).is_some_and(|s| s >= floor) {
        return false;
    }
    // Older semantic envelopes can omit the identifier list.
    context.get("required_identifiers").is_none_or(|ids| {
        let text = row_text(row);
        ids.as_array().is_some_and(|ids| {
            ids.iter().all(|id| {
                id.as_str()
                    .is_some_and(|id| !id.is_empty() && exact_identifier(&text, id))
            })
        })
    })
}

struct Evaluation {
    reason: &'static str,
    coverage: f64,
}

fn row_text(row: &Value) -> String {
    format!(
        "{} {}",
        row["entity"].as_str().unwrap_or(""),
        row["text"].as_str().unwrap_or("")
    )
}

fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn query_terms(query: &str) -> Vec<String> {
    let mut seen = BTreeSet::new();
    words(query)
        .into_iter()
        .filter(|s| !STOP.contains(&s.as_str()) && seen.insert(s.clone()))
        .collect()
}

fn identifier_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '/')
}

/// A plain hyphenated word ("read-only", "follow-up", a kebab-case label) is
/// prose. Its parts participate in lexical coverage as ordinary terms.
/// Requiring the exact hyphenated form refused held knowledge whose text used
/// a different join or spacing.
fn hyphenated_prose(token: &str) -> bool {
    token.contains('-') && token.chars().all(|c| c.is_alphabetic() || c == '-')
}

fn identifiers(query: &str) -> Vec<String> {
    query
        .split(|c: char| !identifier_char(c))
        .map(|s| s.trim_matches(|c| matches!(c, '.' | ':' | '/')))
        .filter(|s| {
            !s.is_empty()
                && !hyphenated_prose(s)
                && (s.chars().any(|c| matches!(c, '-' | '_' | '.' | ':' | '/'))
                    || (s.len() >= 7 && s.chars().all(|c| c.is_ascii_hexdigit())))
        })
        .map(str::to_lowercase)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// Characters that always continue an identifier across a match boundary.
fn joins_identifier(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '-' | '_')
}

fn exact_identifier(text: &str, id: &str) -> bool {
    let text = text.to_lowercase();
    text.match_indices(id).any(|(start, _)| {
        // A namespace prefix or path before the match ("a:<id>", ".../<id>")
        // is a delimiter, not a longer identifier.
        let before = text[..start].chars().next_back();
        // After the match, '.', ':' and '/' extend the identifier only when
        // more identifier follows ("aegis-k4uz.1"); a sentence period or a
        // trailing colon ends it.
        let mut after = text[start + id.len()..].chars();
        let extends = match after.next() {
            Some(c) if joins_identifier(c) => true,
            Some('.' | ':' | '/') => after.next().is_some_and(char::is_alphanumeric),
            _ => false,
        };
        !before.is_some_and(joins_identifier) && !extends
    })
}

#[cfg(test)]
#[path = "search_confidence_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "search_admission_replay_tests.rs"]
mod admission_replay;
