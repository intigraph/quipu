//! Default-OFF central composed reads. No owner grants or legacy fallback.
use super::*;
use quipu::{
    read_authorization::{AuthorizedRead, ComposedQueryOutput, ComposedReadAdmission},
    sparql::dataset_plan::{self, DatasetPlan},
    store::graph_owner::GraphSetDataset,
};
use std::{
    collections::BTreeSet,
    sync::Arc,
    time::{Duration, Instant},
};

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
    match dataset_plan::plan(
        &parsed,
        serving.dataset.catalog(),
        serving.dataset.attach_limit(),
    )
    .map_err(quipu::Error::from)?
    {
        DatasetPlan::Legacy => Ok(None),
        DatasetPlan::Composed { graphs } => {
            if [
                "tx",
                "valid_at",
                "fork",
                "graph",
                "include_kinds",
                "entailment",
            ]
            .iter()
            .any(|k| input.get(*k).is_some())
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
fn authenticate(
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
        policy = policy.with_named(crate::auth::load_registry(file).map_err(|_| denied())?);
    }
    let generation =
        authorize_bearers(true, false, &policy, header, quipu::time::epoch_secs()).generation;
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
fn current(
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
    query_blocking(false, false, None, move || {
        let names: Vec<_> = graphs.iter().map(String::as_str).collect();
        let expiry = quipu::time::epoch_secs() + serving.timeout.as_secs().max(1);
        let result = loop {
            if Instant::now() >= deadline {
                return Ok(unavailable_response());
            }
            let Ok(permit) = serving.admission.try_reserve() else {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            };
            let result = serving
            .dataset
            .read_attached(&names, deadline, |reads, checkout| {
                if require_substring {
                    checkout.require_substring()?;
                    // A current-only index cannot describe a pre-publication cut.
                    if reads.iter().any(|r| r.local_tx != r.published_tx) {
                        return Err(quipu::Error::InvalidValue("supported complete substring index is not ready; explicit operator preparation is required".into()));
                    }
                }
                let now = quipu::time::epoch_secs();
                let authority =
                    AuthorizedRead::for_central_reader(&original, graphs.clone(), now, expiry)?;
                let view = authority.open_attached_cut(reads, checkout, permit, now, deadline)?;
                let view = if graphs.contains(quipu::schema::ROOT_GRAPH_IRI) {
                    view.with_root_default()?
                } else {
                    view
                };
                let output = view.central_response(&input, format, now, |json| {
                    crate::input_fields::annotate_query(&input, json)
                })?;
                #[cfg(test)]
                if let Some(barrier) = &serving.before_recheck {
                    barrier();
                }
                let identity = current(&serving, &headers, &original)?;
                view.recheck_central(Some(&identity), reads, quipu::time::epoch_secs())
                    .map_err(|_| {
                        quipu::Error::CannotVerify("composed binding or deadline changed".into())
                    })?;
                Ok(output)
            });
            if result.as_ref().err().is_some_and(transient_capture) && Instant::now() < deadline {
                // Every failed capture released its partial fences, snapshots
                // and reservation. Never wait while retaining another owner.
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            break result;
        };
        let (output, truncated, inference) = match result {
            Ok(answer) => answer,
            Err(quipu::Error::PolicyDenied(message)) if message == "composed read denied" => {
                return Err(denied().into());
            }
            Err(quipu::Error::InvalidValue(message)) => {
                return Err(quipu::Error::InvalidValue(message).into());
            }
            Err(_) => return Ok(unavailable_response()),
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
        if format.is_some() {
            response_headers.insert(
                "x-quipu-truncated",
                axum::http::HeaderValue::from_static(if truncated { "true" } else { "false" }),
            );
            crate::input_fields::query_header(&input, &mut response_headers);
            if let Some(inference) = inference.and_then(|s| s.parse().ok()) {
                response_headers.insert("x-quipu-inference", inference);
            }
        }
        Ok((
            response_headers,
            axum::body::Body::from(Bytes::from_owner(Output(output))),
        )
            .into_response())
    })
    .await
}

// Retry resource contention only. Missing/foreign owners, undecided publication,
// authorization and query failures keep their original refusal.
fn transient_capture(error: &quipu::Error) -> bool {
    let quipu::Error::PolicyDenied(message) = error else {
        return false;
    };
    [
        "strict participant commit fence occupied",
        "strict participant read pool occupied",
        "composition connection pool occupied",
        "legacy committed cut changed during capture",
    ]
    .iter()
    .any(|reason| message.ends_with(reason))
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
