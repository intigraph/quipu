//! Authenticated reads of one routed graph-set owner (aegis-n0wc.5.2).
//!
//! Mounted ONLY with `[quipu.graph_sets.reads]`: `POST /graph-sets/query`.
//! The authority sequence is the pilot's `/owner/query` (`owner_pilot_read`)
//! and reuses its helpers: one named bearer resolved in a separate registry, a
//! policy file on no data inode, a grant for every selected graph, an
//! admission permit held across the blocking queue, one strict snapshot, and
//! a recheck of policy and identity after evaluation. Nothing is discovered
//! from a request.
//!
//! The selection is the members of exactly ONE routed owner. ROOT, legacy
//! members, two owners or a mix refuse 409 after authorization; there is no
//! legacy fallback. An optional composition `cut` (a routed `/update`
//! receipt's `owner.cut`) answers only at the owner's published head: a cut
//! behind head refuses 409 naming the requested and current cut, because
//! historical evaluation (vector mode) does not exist. Every answer carries
//! the cut it was read at in [`CUT_HEADER`]. Authorization runs BEFORE any cut
//! is interpreted, so an unauthorized caller never learns a head.
use crate::{
    base::AppError,
    knot_durable::owner::dataset::read::{
        ReadConfig, identity, load_registry, separate_policy_files,
    },
};
use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{OriginalUri, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use quipu::{
    read_authorization::{ComposedQueryOutput, ComposedReadAdmission, ReadOperation},
    store::{
        composition_cut::CompositionCut,
        graph_owner::{GraphSetRouter, SetTarget},
    },
};
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

/// Response header naming the cut an answer was read at.
pub(crate) const CUT_HEADER: &str = "quipu-composition-cut";
/// Most graphs one read may select (one owner's members).
const MAX_GRAPHS: usize = 64;
/// Longest accepted cut token.
const MAX_CUT_BYTES: usize = 16 * 1024;

#[derive(Clone)]
struct Serving {
    router: &'static GraphSetRouter,
    files: Arc<Vec<PathBuf>>,
    config: ReadConfig,
    admission: ComposedReadAdmission,
    /// Test barrier run BEFORE every policy/identity recheck (after
    /// evaluation, and before each 409/400 outcome), so a test can change
    /// authority at exactly that point.
    #[cfg(test)]
    before_recheck: Option<Arc<dyn Fn() + Send + Sync>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    query: String,
    graphs: Vec<String>,
    #[serde(default)]
    cut: Option<String>,
}

/// What an authorized read produced. Cut and selection refusals are outcomes,
/// not errors, so they keep their own status instead of collapsing to 503.
enum Outcome {
    Answer(ComposedQueryOutput, String),
    Spans,
    BadCut(String),
    CutRefused(String),
    Behind {
        requested: String,
        head: String,
    },
    /// The post-evaluation recheck refused: authority changed mid-request.
    /// Answered like any denial, carrying no cut, head or selection.
    Revoked,
}

/// Policy or identity refusals from a recheck become [`Outcome::Revoked`];
/// anything else (an unreadable policy file, I/O) stays UNKNOWN.
fn revoked(result: quipu::Result<()>) -> quipu::Result<Option<Outcome>> {
    match result {
        Ok(()) => Ok(None),
        Err(quipu::Error::PolicyDenied(_) | quipu::Error::InvalidValue(_)) => {
            Ok(Some(Outcome::Revoked))
        }
        Err(error) => Err(error),
    }
}

/// The `/graph-sets/query` router over the process-lifetime `router`. Startup
/// refuses (never mounts a weaker read) when the authority is unusable.
/// `files` are every data file of the catalog: the policy may share none.
pub(crate) fn routes(
    router: &'static GraphSetRouter,
    files: Vec<PathBuf>,
    config: ReadConfig,
    admission: ComposedReadAdmission,
) -> Result<Router, AppError> {
    mount(router, files, config, admission, |serving| serving)
}

/// [`routes`] with a barrier between evaluation and the recheck (tests only).
#[cfg(test)]
fn routes_with_recheck_barrier(
    router: &'static GraphSetRouter,
    files: Vec<PathBuf>,
    config: ReadConfig,
    admission: ComposedReadAdmission,
    barrier: Arc<dyn Fn() + Send + Sync>,
) -> Result<Router, AppError> {
    mount(router, files, config, admission, |mut serving| {
        serving.before_recheck = Some(barrier);
        serving
    })
}

fn mount(
    router: &'static GraphSetRouter,
    files: Vec<PathBuf>,
    config: ReadConfig,
    admission: ComposedReadAdmission,
    finish: impl FnOnce(Serving) -> Serving,
) -> Result<Router, AppError> {
    if config.timeout.is_zero() || config.timeout > Duration::from_secs(30) {
        return Err(refuse("bounded graph-set read timeout required"));
    }
    separate_policy_files(&files, &config)?;
    config.policy.open_policy()?.snapshot()?;
    load_registry(&config.registry)?;
    Ok(Router::new()
        .route("/graph-sets/query", post(query))
        .layer(axum::extract::DefaultBodyLimit::max(131_072))
        .with_state(finish(Serving {
            router,
            files: Arc::new(files),
            config,
            admission,
            #[cfg(test)]
            before_recheck: None,
        })))
}

/// The authority a recheck judges against, re-read from disk (never the
/// admission-time copy): the separate policy file and the registry identity.
/// Runs the test barrier first, so a test changes authority at this point.
fn current_authority(
    serving: &Serving,
    header: &str,
    evidence: &quipu::transaction_auth::Identity,
) -> quipu::Result<(
    quipu::read_authorization::ReadPolicy,
    quipu::read_authorization::ReadIdentity,
)> {
    run_barrier(serving);
    separate_policy_files(&serving.files, &serving.config)?;
    let current = serving.config.policy.open_policy()?.snapshot()?;
    let who = identity(&serving.config.registry, header, evidence)?;
    Ok((current, who))
}

/// The test barrier before a recheck; nothing outside tests.
#[cfg(test)]
fn run_barrier(serving: &Serving) {
    if let Some(barrier) = &serving.before_recheck {
        barrier();
    }
}

#[cfg(not(test))]
fn run_barrier(_: &Serving) {}

fn refuse(message: &str) -> AppError {
    quipu::Error::PolicyDenied(format!("graph-set reads: {message}")).into()
}

/// The named kind in a `composition cut refused (<kind>): ...` error.
fn cut_kind(error: &quipu::Error) -> String {
    let text = error.to_string();
    text.split_once("composition cut refused (")
        .and_then(|(_, rest)| rest.split_once(')'))
        .map_or_else(|| "unknown".to_owned(), |(kind, _)| kind.to_owned())
}

struct Output(ComposedQueryOutput);
impl AsRef<[u8]> for Output {
    fn as_ref(&self) -> &[u8] {
        self.0.as_bytes()
    }
}

fn status(code: StatusCode, body: serde_json::Value) -> Response {
    (
        code,
        [(header::CACHE_CONTROL, "private, no-store")],
        Json(body),
    )
        .into_response()
}

fn unavailable() -> Response {
    status(
        StatusCode::SERVICE_UNAVAILABLE,
        serde_json::json!({"error":"composed read unavailable", "outcome":"UNKNOWN"}),
    )
}

// Errors after entering physical owner capture are availability/verification
// failures, even when the owner fence reports them as PolicyDenied.
fn owner_read_unknown(_: quipu::Error) -> quipu::Error {
    quipu::Error::CannotVerify("composed read unavailable".into())
}

async fn query(
    State(serving): State<Serving>,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
    Json(input): Json<Input>,
) -> Response {
    let deny = || {
        status(
            StatusCode::FORBIDDEN,
            serde_json::json!({"error":"composed read denied"}),
        )
    };
    let Some(evidence) = crate::auth::request_identity() else {
        return deny();
    };
    if uri.query().is_some()
        || headers.get_all(header::AUTHORIZATION).iter().count() != 1
        || input.query.len() > 65_536
        || input.graphs.is_empty()
        || input.graphs.len() > MAX_GRAPHS
        || input.cut.as_ref().is_some_and(|c| c.len() > MAX_CUT_BYTES)
    {
        return deny();
    }
    let selected: BTreeSet<String> = input.graphs.iter().cloned().collect();
    if selected.len() != input.graphs.len() {
        return deny();
    }
    let Some(header) = headers
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .map(str::to_owned)
    else {
        return deny();
    };
    // Deadline before the blocking queue; one reservation across it.
    let deadline = Instant::now() + serving.config.timeout;
    let Ok(permit) = serving.admission.try_reserve() else {
        return unavailable();
    };
    let graphs = input.graphs.clone();
    let result = crate::base::spawn_tracked(move || -> quipu::Result<Outcome> {
        let now = quipu::time::epoch_secs();
        let config = &serving.config;
        let who = identity(&config.registry, &header, &evidence)?;
        separate_policy_files(&serving.files, config)?;
        let policy = config.policy.open_policy()?.snapshot()?;
        let authorized = policy.authorize(&who, ReadOperation::Query, Some(&selected), now)?;
        // Scope denials are policy decisions, before owner capture can turn
        // failures into UNKNOWN. Capture, budget and evaluation keep 503.
        authorized.check_query_scope(&input.query)?;
        // Every outcome that is not an answer is rechecked like an answer
        // (#1375 security review): a caller revoked mid-request must not
        // learn a head, a cut kind or a selection's placement.
        let recheck_authority = || {
            current_authority(&serving, &header, &evidence).and_then(|(current, who)| {
                current
                    .authorize(
                        &who,
                        ReadOperation::Query,
                        Some(&selected),
                        quipu::time::epoch_secs(),
                    )
                    .map(|_| ())
            })
        };
        let refusal = |outcome: Outcome| -> quipu::Result<Outcome> {
            Ok(revoked(recheck_authority())?.unwrap_or(outcome))
        };
        // Authorized from here, subject to that recheck: selection and cut
        // refusals may name graphs and heads.
        let named: BTreeSet<Option<String>> = selected.iter().cloned().map(Some).collect();
        let owner = match serving.router.target_graphs(&named) {
            Ok(SetTarget::Routed(key)) => serving.router.routed_owner(key),
            _ => None,
        };
        let Some(owner) = owner else {
            return refusal(Outcome::Spans);
        };
        let requested = match input.cut.as_deref().map(CompositionCut::from_token) {
            None => None,
            Some(Ok(cut)) => Some(cut),
            Some(Err(error)) => return refusal(Outcome::BadCut(cut_kind(&error))),
        };
        owner
            .read_members(&selected, deadline, |reads| {
                let at = CompositionCut::capture(reads)?;
                if let Some(cut) = &requested {
                    if let Err(error) = cut.admit(reads) {
                        return refusal(Outcome::CutRefused(cut_kind(&error)));
                    }
                    if !cut.is_at_head(reads) {
                        return refusal(Outcome::Behind {
                            requested: cut.to_token(),
                            head: at.to_token(),
                        });
                    }
                }
                let view = authorized.open_composed_cut(reads, permit, now, deadline)?;
                let output = view.query(&input.query, false, now)?;
                let checked =
                    current_authority(&serving, &header, &evidence).and_then(|(current, who)| {
                        view.recheck(&current, &who, reads, quipu::time::epoch_secs())
                    });
                // A revoked caller is a denial (403), not UNKNOWN (503).
                Ok(revoked(checked)?.unwrap_or(Outcome::Answer(output, at.to_token())))
            })
            // Fences, readers and I/O stay UNKNOWN. Policy decisions made in
            // the closure are already Outcomes, so none is collapsed here.
            .map_err(owner_read_unknown)
    })
    .await;
    match result {
        Ok(Ok(Outcome::Answer(output, cut))) => {
            let Ok(cut) = HeaderValue::from_str(&cut) else {
                return unavailable();
            };
            let content_type = output.content_type();
            (
                [
                    (header::CONTENT_TYPE, HeaderValue::from_static(content_type)),
                    (
                        header::CACHE_CONTROL,
                        HeaderValue::from_static("private, no-store"),
                    ),
                    (header::HeaderName::from_static(CUT_HEADER), cut),
                ],
                Body::from(Bytes::from_owner(Output(output))),
            )
                .into_response()
        }
        Ok(Ok(Outcome::Spans)) => status(
            StatusCode::CONFLICT,
            serde_json::json!({"error":"graph-set read spans files", "graphs": graphs}),
        ),
        Ok(Ok(Outcome::BadCut(kind))) => status(
            StatusCode::BAD_REQUEST,
            serde_json::json!({"error":"composition cut refused", "kind": kind}),
        ),
        Ok(Ok(Outcome::CutRefused(kind))) => status(
            StatusCode::CONFLICT,
            serde_json::json!({"error":"composition cut refused", "kind": kind}),
        ),
        Ok(Ok(Outcome::Behind { requested, head })) => status(
            StatusCode::CONFLICT,
            serde_json::json!({
                "error":"historical cut needs vector mode (not implemented)",
                "kind":"behind-head", "requested": requested, "head": head,
            }),
        ),
        Ok(
            Ok(Outcome::Revoked)
            | Err(quipu::Error::PolicyDenied(_) | quipu::Error::InvalidValue(_)),
        ) => deny(),
        _ => unavailable(),
    }
}

#[cfg(test)]
#[path = "graph_set_read_tests.rs"]
mod tests;
