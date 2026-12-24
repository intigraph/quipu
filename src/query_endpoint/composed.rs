//! Default-OFF central composed reads. No owner grants or legacy fallback.
use super::*;
use quipu::{
    read_authorization::phases::enter,
    read_authorization::{AuthorizedRead, ComposedQueryOutput, ComposedReadAdmission},
    sparql::dataset_plan::{self, DatasetPlan},
    store::graph_owner::GraphSetDataset,
};
use std::{
    collections::BTreeSet,
    sync::Arc,
    time::{Duration, Instant},
};

pub(crate) mod ask;
pub(crate) mod history;
pub(crate) mod legacy_scope;

pub(crate) struct Serving {
    pub dataset: GraphSetDataset,
    pub admission: ComposedReadAdmission,
    pub timeout: Duration,
    pub auth: quipu::config::ServerConfig,
    #[cfg(test)]
    pub before_recheck: Option<Arc<dyn Fn() + Send + Sync>>,
}

pub(crate) fn plan(
    serving: &Serving,
    input: &JsonValue,
) -> Result<Option<BTreeSet<String>>, AppError> {
    let text = input
        .get("query")
        .and_then(JsonValue::as_str)
        .ok_or_else(|| quipu::Error::InvalidValue("missing 'query' parameter".into()))?;
    let parsed = quipu::sparql_structure::parse_query(quipu::sparql::sparql_parser(), text)?
        .map_err(|e| quipu::sparql_structure::query_error(text, &e))?;
    if input
        .get("graph")
        .and_then(JsonValue::as_str)
        .is_some_and(|g| serving.dataset.catalog().member_is_routed(g) == Some(true))
    {
        return Err(quipu::Error::InvalidValue(
            "routed graph parameters require explicit FROM".into(),
        )
        .into());
    }
    let planner = if input.get("tx").is_some_and(JsonValue::is_object) {
        dataset_plan::plan_owner_history
    } else {
        dataset_plan::plan
    };
    match planner(
        &parsed,
        serving.dataset.catalog(),
        serving.dataset.attach_limit(),
    )
    .map_err(quipu::Error::from)?
    {
        DatasetPlan::Legacy => Ok(None),
        DatasetPlan::Composed { graphs } => {
            if ["valid_at", "fork", "graph", "include_kinds", "entailment"]
                .iter()
                .any(|k| input.get(*k).is_some())
                || input.get("tx").is_some_and(|tx| !tx.is_object())
                || ["federated", "execution_profile"]
                    .iter()
                    .any(|k| input.get(*k).and_then(JsonValue::as_bool) == Some(true))
            {
                return Err(quipu::Error::InvalidValue(
                    "composed reads require plain current queries".into(),
                )
                .into());
            }
            Ok(Some(graphs))
        }
    }
}

fn denied() -> quipu::Error {
    quipu::Error::PolicyDenied("composed read denied".into())
}

/// Authenticate the request's single bearer against the CURRENT credential
/// configuration. Ruling B: only named and legacy shared bearers carry.
pub(crate) fn authenticate(
    serving: &Serving,
    headers: &HeaderMap,
) -> quipu::Result<quipu::transaction_auth::Identity> {
    use quipu::http_auth::{AuthGeneration, BearerPolicy, authorize_bearers};
    if headers.get_all(header::AUTHORIZATION).iter().count() != 1 {
        return Err(denied());
    }
    let header = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok());
    let c = &serving.auth;
    let mut policy = BearerPolicy::new(
        c.auth_token.clone(),
        c.previous_auth_token.clone(),
        c.previous_auth_token_expires_at_epoch_secs,
        quipu::time::epoch_secs(),
    )
    .map_err(|_| denied())?;
    if let Some(file) = &c.crew_credentials_file {
        policy = policy.with_named(crate::auth::load_named_registry(file).map_err(|_| denied())?);
    }
    // Central reads always require identity, even on an open-read listener.
    policy.read_requires_credential = true;
    let generation =
        authorize_bearers(false, false, &policy, header, quipu::time::epoch_secs()).generation;
    let identity = match generation {
        Some(AuthGeneration::Named) => {
            let principal = policy.named_principal(header).ok_or_else(denied)?;
            quipu::transaction_auth::Identity {
                principal: principal.iri,
                credential_id: Some(principal.credential_id),
                auth_class: "named_bearer".into(),
                attestation: Default::default(),
            }
        }
        Some(AuthGeneration::Current | AuthGeneration::Previous) => {
            quipu::transaction_auth::Identity {
                principal: "legacy-shared-bearer".into(),
                credential_id: None,
                auth_class: "legacy_shared_bearer".into(),
                attestation: Default::default(),
            }
        }
        _ => return Err(denied()),
    };
    Ok(identity)
}

/// The same reader, re-authenticated now: publication must not outlive a
/// revoked or changed credential.
pub(crate) fn current(
    serving: &Serving,
    headers: &HeaderMap,
    original: &quipu::transaction_auth::Identity,
) -> quipu::Result<quipu::transaction_auth::Identity> {
    let identity = authenticate(serving, headers)?;
    if identity.principal != original.principal
        || identity.credential_id != original.credential_id
        || identity.auth_class != original.auth_class
    {
        return Err(denied());
    }
    Ok(identity)
}

// Declared after the view so its destructor starts the release interval
// before the view is dropped, including on evaluator and recheck errors.
struct ReleasePhase;
impl Drop for ReleasePhase {
    fn drop(&mut self) {
        enter("release");
    }
}

struct Output(ComposedQueryOutput);
impl AsRef<[u8]> for Output {
    fn as_ref(&self) -> &[u8] {
        self.0.as_bytes()
    }
}

pub(crate) async fn answer(
    serving: Arc<Serving>,
    headers: HeaderMap,
    input: JsonValue,
    graphs: BTreeSet<String>,
) -> Result<axum::response::Response, AppError> {
    let shape =
        quipu::request_usage::classify_query(input.get("query").and_then(JsonValue::as_str));
    let observation = crate::query_usage::Observation::new(
        &input,
        crate::request_middleware::request_id(),
        serving.auth.log_query_admission,
        &headers,
    );
    let text = crate::query_usage::query_text(&input);
    eprintln!("{} query start: {text}", quipu::time::now_iso());
    let result = answer_observed(serving, headers, input, graphs, observation, None).await;
    let usage = quipu::request_usage::RequestUsage {
        query_shape: shape,
        result_size: None,
    };
    result
        .map(|mut response| {
            if response
                .extensions()
                .get::<quipu::request_usage::RequestUsage>()
                .is_none()
            {
                response.extensions_mut().insert(usage);
            }
            response
        })
        .map_err(|error| error.with_usage(usage))
}

async fn answer_observed(
    serving: Arc<Serving>,
    headers: HeaderMap,
    input: JsonValue,
    graphs: BTreeSet<String>,
    mut observation: crate::query_usage::Observation,
    named: Option<(quipu::mcp::named_query::split::NamedRead, JsonValue)>,
) -> Result<axum::response::Response, AppError> {
    if input.get("tx").is_some_and(JsonValue::is_object) {
        return history::query(serving, headers, input, graphs).await;
    }
    let require_substring = match headers.get("x-quipu-require-substring") {
        None => false,
        Some(value) if value.as_bytes() == b"v6" => true,
        Some(_) => {
            return Err(
                quipu::Error::InvalidValue("unsupported substring read contract".into()).into(),
            );
        }
    };
    // Authenticate before physical capture; unavailable owners cannot mask a
    // denial. An ordinary /query read is classified NotRequired, so the auth
    // middleware attaches no identity: establish it from the bearer here.
    let original = match crate::auth::request_identity() {
        Some(original) => {
            current(&serving, &headers, &original)?;
            original
        }
        None => authenticate(&serving, &headers)?,
    };
    let deadline = Instant::now() + serving.timeout;
    let started = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| denied())?;
    let expiry = central_expiry(started, serving.timeout);
    let accept = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let format = quipu::w3c::negotiate(accept).or_else(|| {
        (input.get("_sparql_protocol").and_then(JsonValue::as_bool) == Some(true)).then(|| {
            match quipu::request_usage::classify_query(
                input.get("query").and_then(JsonValue::as_str),
            ) {
                quipu::request_usage::QueryShape::Select
                | quipu::request_usage::QueryShape::Ask => quipu::w3c::ResultFormat::SparqlJson,
                _ => quipu::w3c::ResultFormat::Turtle,
            }
        })
    });
    let strict = quipu::rdf_terms_v2::accepts(accept);
    let stamp = observation.admission_stamp();
    query_blocking(false, false, stamp, move || {
        observation.dispatched();
        observation.waiting();
        let result: Result<axum::response::Response, AppError> = observation.composed(serving.auth.log_query_phases, |observation| {
        let names: Vec<_> = graphs.iter().map(String::as_str).collect();
        let mut waiting_for_permit = false;
        let result = loop {
            quipu::sparql::cancellation::check()?;
            if Instant::now() >= deadline {
                if waiting_for_permit {
                    return Ok(unavailable_response());
                }
                return Err(deadline_error(serving.timeout).into());
            }
            let Ok(permit) = serving.admission.try_reserve() else {
                waiting_for_permit = true;
                std::thread::sleep(Duration::from_millis(5));
                continue;
            };
            waiting_for_permit = false;
            let result = serving
            .dataset
            .read_attached(&names, deadline, |reads, checkout| {
                observation.acquired();
                // Preserve view and evaluator errors separately from capture.
                enter("authorize");
                let evaluated = (|| {
                if require_substring {
                    checkout.require_substring()?;
                    // A current-only index cannot describe a pre-publication cut.
                    if reads.iter().any(|r| r.local_tx != r.published_tx) {
                        return Err(quipu::Error::InvalidValue("supported complete substring index is not ready; explicit operator preparation is required".into()).into());
                    }
                }
                let now = quipu::time::epoch_secs();
                let authority =
                    AuthorizedRead::for_central_reader(&original, graphs.clone(), now, expiry)?;
                enter("open_view");
                let view = authority.open_attached_cut(reads, checkout, permit, now, deadline)?;
                let view = if graphs.contains(quipu::schema::ROOT_GRAPH_IRI) {
                    view.with_root_default()?
                } else {
                    view
                };
                let _release = ReleasePhase;
                enter("prepare_query");
                let output = if let Some((read, request)) = &named {
                    view.central_named_response(read, now, |json| {
                        crate::input_fields::annotate("quipu::tool_ask", request, json)
                    })?
                } else if strict {
                    view.central_response_terms_v2(&input, now)?
                } else {
                    view.central_response(&input, format, now, |json| {
                        crate::input_fields::annotate_query(&input, json)
                    })?
                };
                enter("recheck");
                #[cfg(test)]
                if let Some(barrier) = &serving.before_recheck {
                    barrier();
                }
                let identity = current(&serving, &headers, &original)?;
                if Instant::now() >= deadline {
                    return Err(EvaluationFailure::Query(deadline_error(serving.timeout)));
                }
                view.recheck_central(Some(&identity), reads, quipu::time::epoch_secs())
                    .map_err(|_| EvaluationFailure::BindingChanged)?;
                Ok(output)
                })();
                enter("release");
                Ok(evaluated)
            });
            if result.as_ref().err().is_some_and(quipu::error::capture_contention::is_transient) && Instant::now() < deadline {
                enter("capture");
                // Every failed capture released its partial fences, snapshots
                // and reservation. Never wait while retaining another owner.
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            enter("response");
            if Instant::now() >= deadline {
                return Err(deadline_error(serving.timeout).into());
            }
            break match result {
                Ok(result) => result,
                Err(error) => return capture_error(error),
            };
        };
        let (output, truncated, inference) = match result {
            Ok(answer) => answer,
            Err(error) => return evaluation_error(error),
        };
        let mut response_headers = HeaderMap::new();
        response_headers.insert(
            header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static(output.content_type()),
        );
        response_headers.insert(
            header::CACHE_CONTROL,
            axum::http::HeaderValue::from_static("private, no-store"),
        );
        if require_substring {
            response_headers.insert("x-quipu-substring-index", axum::http::HeaderValue::from_static("v6"));
        }
        if strict || format.is_some() {
            response_headers.insert(
                "x-quipu-truncated",
                axum::http::HeaderValue::from_static(if truncated { "true" } else { "false" }),
            );
            crate::input_fields::query_header(&input, &mut response_headers);
            if let Some(inference) = inference.and_then(|s| s.parse().ok()) {
                response_headers.insert("x-quipu-inference", inference);
            }
        }
        let usage = quipu::request_usage::RequestUsage {
            query_shape: quipu::request_usage::classify_query(input.get("query").and_then(JsonValue::as_str)),
            result_size: output.result_size(),
        };
        let mut response = (
            response_headers,
            axum::body::Body::from(Bytes::from_owner(Output(output))),
        )
            .into_response();
        response.extensions_mut().insert(usage);
        Ok(response)
        });
        observation.finished(result.as_ref().is_ok_and(|response| response.status().is_success()));
        result
    })
    .await
}

// Central authority expires at the request deadline. Its exclusive epoch
// bound must cover the last fractional second. The monotonic deadline still
// gates publication at the exact instant, even within that second.
fn central_expiry(started: Duration, timeout: Duration) -> u64 {
    let end = started + timeout;
    end.as_secs() + u64::from(end.subsec_nanos() != 0)
}

fn deadline_error(timeout: Duration) -> quipu::Error {
    quipu::Error::RequestTimeout {
        elapsed_ms: timeout.as_millis(),
        limit_ms: timeout.as_millis(),
    }
}

fn capture_error(error: quipu::Error) -> Result<axum::response::Response, AppError> {
    let unavailable = match &error {
        quipu::Error::Sqlite(_) => true,
        quipu::Error::PolicyDenied(message) => {
            message.starts_with("graph owner:")
                || quipu::error::capture_contention::is_transient(&error)
        }
        _ => false,
    };
    if unavailable {
        Ok(unavailable_response())
    } else {
        Err(error.into())
    }
}

enum EvaluationFailure {
    Query(quipu::Error),
    BindingChanged,
}

impl From<quipu::Error> for EvaluationFailure {
    fn from(error: quipu::Error) -> Self {
        Self::Query(error)
    }
}

fn evaluation_error(error: EvaluationFailure) -> Result<axum::response::Response, AppError> {
    match error {
        EvaluationFailure::BindingChanged => Ok(unavailable_response()),
        EvaluationFailure::Query(error) => Err(error.into()),
    }
}

fn unavailable_response() -> axum::response::Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        axum::Json(json!({"error":"composed read unavailable", "outcome":"incomplete-read"})),
    )
        .into_response()
}

#[cfg(test)]
mod tests;
