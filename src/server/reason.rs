//! `POST /reason` — on-demand Datalog evaluation over REST — and the
//! `POST /shapes` handler that keeps the reactive ruleset live.
//!
//! Both close gap G6 of `docs/design/semantic-reasoning-gaps.md` (quipu-923):
//! reasoning was CLI + MCP + library only, and the reactive reasoner's ruleset
//! was a snapshot taken at server startup, so rules loaded through `/shapes`
//! needed a restart to take effect — a wart recorded in
//! `shapes/aegis-class-subsumption.rules.ttl` as having bitten that
//! workstream five times.

use axum::extract::State;
use serde_json::{Value as JsonValue, json};

use super::SharedStore;
use super::base::{AppError, blocking};

/// `POST /shapes` — load/remove shapes, then put the stored rules in force.
///
/// A set with an unusable rule is refused by the tool before it is stored.
/// After a successful load or remove the registered
/// [`quipu::ReactiveReasoner`] takes the new rules in the same writer turn, so
/// the very next write derives under them, and the facts already in the store
/// are settled before the answer goes out (see `rule_settlement`).
pub(crate) async fn shapes(
    State(s): State<SharedStore>,
    axum::Json(i): axum::Json<JsonValue>,
) -> Result<axum::Json<JsonValue>, AppError> {
    blocking(move || {
        #[cfg(feature = "reactive-reasoner")]
        let writes = matches!(
            i.get("action").and_then(JsonValue::as_str),
            Some("load" | "remove")
        );
        #[cfg(feature = "reactive-reasoner")]
        let mut swapped = None;
        #[cfg_attr(not(feature = "reactive-reasoner"), allow(unused_mut))]
        let (mut out, work) = {
            let mut st = s.lock();
            // Registry changes and dependent mapping flags settle through the
            // mutable writer, before any post-commit observer runs.
            let out = quipu::tool_shapes(&mut st, &i)?;
            #[cfg(feature = "reactive-reasoner")]
            if writes && let Some(reasoner) = &s.reasoner {
                swapped = Some(rule_settlement::swap(&st, reasoner));
            }
            (out, st.take_deferred_embed())
        };
        if let Some(work) = work {
            super::tools::finish_deferred_embed(&s, &work)?;
        }
        #[cfg(feature = "reactive-reasoner")]
        if let Some(swapped) = swapped {
            rule_settlement::finish(&s, swapped, &mut out);
        }
        Ok(axum::Json(super::input_fields::annotate(
            "quipu_shapes",
            &i,
            out,
        )))
    })
    .await
}

/// `POST /proposal/accept` — an accepted shape proposal stores a shape set
/// like `/shapes` does, so its rules take effect in the same way.
pub(crate) async fn accept_proposal(
    State(s): State<SharedStore>,
    headers: axum::http::HeaderMap,
    matched: Option<axum::extract::MatchedPath>,
    input: axum::Json<JsonValue>,
) -> Result<axum::Json<JsonValue>, AppError> {
    let accepted = super::tools::accept_proposal(State(s.clone()), headers, matched, input).await?;
    #[cfg(feature = "reactive-reasoner")]
    if s.reasoner.is_some() {
        return blocking(move || {
            let axum::Json(mut out) = accepted;
            if let Some(reasoner) = &s.reasoner {
                let swapped = rule_settlement::swap(&s.lock(), reasoner);
                rule_settlement::finish(&s, swapped, &mut out);
            }
            Ok(axum::Json(out))
        })
        .await;
    }
    Ok(accepted)
}

/// `POST /explain` — walk a fact's derivation chain (quipu-923, gap G8).
///
/// Body: `s`, `p`, `o` (IRIs; a non-IRI `o` is treated as a string literal),
/// optional `depth`. Read-only: it resolves provenance already in the fact
/// log and commits nothing, so it runs on the read pool.
#[cfg(not(feature = "owl"))]
pub(crate) async fn explain(
    State(_s): State<SharedStore>,
    axum::Json(_i): axum::Json<JsonValue>,
) -> Result<axum::Json<JsonValue>, AppError> {
    // Registered even without the feature, like /ontology: a 404 cannot
    // distinguish "not compiled in" from "no route".
    Err(quipu::Error::InvalidValue(
        "/explain is registered but this binary was built WITHOUT the `owl` feature. \
         Rebuild with --features owl (release builds use --features full)."
            .into(),
    )
    .into())
}

/// `POST /explain` — walk a fact's derivation chain (quipu-923, gap G8).
#[cfg(feature = "owl")]
pub(crate) async fn explain(
    State(s): State<SharedStore>,
    axum::Json(i): axum::Json<JsonValue>,
) -> Result<axum::Json<JsonValue>, AppError> {
    blocking(move || {
        let field = |k: &str| -> Result<String, AppError> {
            Ok(i.get(k)
                .and_then(JsonValue::as_str)
                .ok_or_else(|| {
                    quipu::Error::InvalidValue(format!("missing required field `{k}` (an IRI)"))
                })?
                .to_string())
        };
        let (subject, predicate, object) = (field("s")?, field("p")?, field("o")?);
        let depth = i
            .get("depth")
            .and_then(JsonValue::as_u64)
            .map_or(quipu::explain::DEFAULT_EXPLAIN_DEPTH, |d| d as usize);
        let tree = quipu::explain::explain(&s.read(), &subject, &predicate, &object, depth)?;
        Ok(axum::Json(super::input_fields::annotate(
            "quipu_explain",
            &i,
            tree,
        )))
    })
    .await
}

/// `POST /reason` — run a Datalog ruleset to fixpoint and persist derivations.
///
/// Body:
/// - `rules` (optional): inline rule Turtle. Absent, the stored combined
///   shapes are used — the same source the reactive reasoner reads.
/// - `prefix` (optional): default IRI prefix for unqualified predicate names.
/// - `graph` (optional): a named graph IRI; premises and derivations are both
///   scoped to it (`evaluate_in_graph`). Absent means ROOT.
/// - `timestamp` (optional): valid-from for the derived facts; defaults to now.
///
/// - `withdraw` (optional, alone): ids of rules that are no longer stored.
///   Nothing is evaluated for them; what they derived is withdrawn from every
///   graph, as removing them through `/shapes` would have done.
///
/// Response reports rules run, strata, asserted/retracted counts, the per-rule
/// delta — the same numbers `quipu reason` prints — and `rejected`: the rules
/// that did not run, each with its error. Only a request with no usable rule at
/// all is refused.
pub(crate) async fn reason(
    State(s): State<SharedStore>,
    axum::Json(i): axum::Json<JsonValue>,
) -> Result<axum::Json<JsonValue>, AppError> {
    blocking(move || {
        let out = match i.get("withdraw") {
            Some(ids) => rule_settlement::withdraw(&s, &i, ids)?,
            None => evaluate(&s, &i)?,
        };
        Ok(axum::Json(super::input_fields::annotate(
            "quipu_reason",
            &i,
            out,
        )))
    })
    .await
}

fn evaluate(s: &SharedStore, i: &JsonValue) -> Result<JsonValue, AppError> {
    let mut st = s.lock();
    let inline = i.get("rules").and_then(JsonValue::as_str);
    let ttl = match inline {
        Some(r) => r.to_string(),
        None => st.get_combined_shapes()?.ok_or_else(|| {
            quipu::Error::InvalidValue(
                "no rules: pass `rules` (Turtle) or load rules via POST /shapes first".into(),
            )
        })?,
    };
    let prefix = i
        .get("prefix")
        .and_then(JsonValue::as_str)
        .or(Some(st.base_ns()));
    let checked = quipu::reasoner::check_rules(&ttl, prefix)
        .map_err(|e| quipu::Error::InvalidValue(format!("rules failed to parse: {e}")))?;
    let ruleset = checked.ruleset;
    if ruleset.is_empty() {
        let faults: Vec<_> = checked.rejected.iter().map(ToString::to_string).collect();
        return Err(quipu::Error::InvalidValue(if faults.is_empty() {
            "no `a rule:Rule` subjects found in the rules".into()
        } else {
            format!("no usable rule: {}", faults.join("; "))
        })
        .into());
    }

    let timestamp = i
        .get("timestamp")
        .and_then(JsonValue::as_str)
        .map_or_else(quipu::time::now_iso, str::to_string);
    let graph = match i.get("graph").and_then(JsonValue::as_str) {
        Some(graph_iri) => {
            // Derivations go to a companion graph, which the fence does not cover.
            st.refuse_moved_graph(graph_iri)?;
            st.lookup(graph_iri)?
                .ok_or_else(|| quipu::Error::InvalidValue(format!("unknown graph <{graph_iri}>")))?
        }
        None => quipu::schema::ROOT_GRAPH,
    };
    st.intern_rule_heads(&ruleset)?;
    let report = quipu::reasoner::evaluate_in_graph(&mut st, &ruleset, &timestamp, graph)
        .map_err(|e| quipu::Error::Store(format!("reasoner error: {e}")))?;
    if inline.is_none() {
        // Every stored rule just ran here, so nothing is pending any more.
        st.clear_pending_derivations(graph)?;
    }

    Ok(json!({
        "rules": ruleset.len(),
        "strata_run": report.strata_run,
        "asserted": report.asserted,
        "retracted": report.retracted,
        "per_rule": report
            .per_rule
            .iter()
            .map(|(id, n)| json!({"rule": id, "asserted": n}))
            .collect::<Vec<_>>(),
        "rejected": rule_settlement::rejected_json(&checked.rejected),
    }))
}

#[path = "rule_settlement.rs"]
mod rule_settlement;
#[cfg(feature = "reactive-reasoner")]
pub(crate) use rule_settlement::{register_reasoner, resume};

#[cfg(all(test, feature = "reactive-reasoner"))]
#[path = "rule_lifecycle_tests.rs"]
mod rule_lifecycle_tests;
