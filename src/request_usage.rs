//! Bounded, structured HTTP usage metadata for request logs.
//!
//! This module deliberately records shapes and counts rather than request or
//! response bodies. Operators can answer how Quipu is used without copying
//! bearer credentials, arbitrary graph content, or high-cardinality query text
//! into the log index.

use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
/// Authorization result established by the auth middleware.
pub enum AuthOutcome {
    /// Inner middleware has not yet completed or supplied a result.
    Pending,
    /// The endpoint is a read and requires no credential.
    NotRequired,
    /// The endpoint is a write on a server configured without a token.
    OpenWrite,
    /// The current configured bearer authenticated the write.
    AuthenticatedCurrent,
    /// The temporary previous bearer authenticated during its grace window.
    AuthenticatedPrevious,
    /// An additive named credential authenticated the write.
    AuthenticatedNamed,
    /// A signed write (session attestation) authenticated the write.
    AuthenticatedAttested,
    /// The write lacked the configured bearer or supplied the wrong one.
    Unauthorized,
    /// Server read-only mode refused the write regardless of credentials.
    ReadOnly,
    /// An endpoint that requires no credential received an `Authorization`
    /// header that authenticates no configured credential. The request is
    /// still served as an anonymous read; the outcome records that the
    /// presented credential failed instead of reporting `not_required`.
    Invalid,
}

impl AuthOutcome {
    /// Stable, low-cardinality value written to the structured log.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::NotRequired => "not_required",
            Self::OpenWrite => "open_write",
            Self::AuthenticatedCurrent => "authenticated_current",
            Self::AuthenticatedPrevious => "authenticated_previous",
            Self::AuthenticatedNamed => "authenticated_named",
            Self::AuthenticatedAttested => "authenticated_attested",
            Self::Unauthorized => "unauthorized",
            Self::ReadOnly => "read_only",
            Self::Invalid => "invalid",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
/// Top-level SPARQL operation class, without recording query text.
pub enum QueryShape {
    /// SPARQL SELECT.
    Select,
    /// SPARQL ASK.
    Ask,
    /// SPARQL CONSTRUCT.
    Construct,
    /// SPARQL DESCRIBE.
    Describe,
    /// Text was present but no supported operation token was found.
    Unknown,
    /// The JSON request contained no string `query` field.
    Missing,
}

impl QueryShape {
    /// Stable, low-cardinality value written to the structured log.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Select => "select",
            Self::Ask => "ask",
            Self::Construct => "construct",
            Self::Describe => "describe",
            Self::Unknown => "unknown",
            Self::Missing => "missing",
        }
    }
}

/// Metadata a handler attaches to its response for the outer log middleware.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RequestUsage {
    /// Classified SPARQL operation.
    pub query_shape: QueryShape,
    /// Number of returned rows, triples, or ASK result values. `None` when the
    /// query returned no result (it failed or hit its deadline): unknown, which
    /// is not the same as an empty result.
    pub result_size: Option<usize>,
}

/// Classify a SPARQL query by its first operation keyword.
#[must_use]
pub fn classify_query(query: Option<&str>) -> QueryShape {
    let Some(query) = query else {
        return QueryShape::Missing;
    };
    // PREFIX/BASE declarations may contain words such as `select` in their
    // labels or IRIs, so strip the prologue before reading the operation token.
    let mut rest = query.trim_start();
    loop {
        if rest.starts_with('#') {
            rest = rest
                .split_once('\n')
                .map_or("", |(_, tail)| tail)
                .trim_start();
            continue;
        }
        let upper = rest.to_ascii_uppercase();
        if upper.starts_with("PREFIX ") || upper.starts_with("BASE ") {
            rest = rest
                .find('>')
                .map_or("", |end| &rest[end + 1..])
                .trim_start();
            continue;
        }
        break;
    }
    let operation = rest
        .split(|c: char| !c.is_ascii_alphabetic())
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match operation.as_str() {
        "select" => QueryShape::Select,
        "ask" => QueryShape::Ask,
        "construct" => QueryShape::Construct,
        "describe" => QueryShape::Describe,
        _ => QueryShape::Unknown,
    }
}

/// Extract the public result cardinality already present in Quipu's JSON shape.
#[must_use]
pub fn json_result_size(value: &Value) -> usize {
    value
        .get("count")
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .or_else(|| value.get("rows").and_then(Value::as_array).map(Vec::len))
        .or_else(|| value.get("triples").and_then(Value::as_array).map(Vec::len))
        .or_else(|| value.get("result").and_then(Value::as_bool).map(|_| 1))
        .unwrap_or(0)
}

/// Serialize one request lifecycle event as a single JSON log line.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn structured_request_log(
    event: &str,
    request_id: u64,
    client: &str,
    task: &str,
    method: &str,
    path: &str,
    endpoint: &str,
    status: Option<u16>,
    duration_ms: Option<u128>,
    auth: AuthOutcome,
    usage: Option<RequestUsage>,
) -> String {
    let mut record = json!({
        "timestamp": crate::time::now_iso(),
        "event": event,
        "request_id": request_id,
        "client": client,
        "task": task,
        "method": method,
        "path": path,
        "endpoint": endpoint,
        "auth_outcome": auth.as_str(),
    });
    if let Some(status) = status {
        record["status"] = json!(status);
    }
    if let Some(duration_ms) = duration_ms {
        record["duration_ms"] = json!(duration_ms);
    }
    if let Some(usage) = usage {
        record["query_shape"] = json!(usage.query_shape.as_str());
        record["result_size"] = json!(usage.result_size);
    }
    record.to_string()
}

/// Longest client-declared request label, in bytes.
pub const REQUEST_LABEL_MAX: usize = 64;

/// A client-declared request label (`x-quipu-source`, `x-quipu-operation`):
/// `[a-z][a-z0-9._-]{0,63}`. Syntax only: any client may declare any label,
/// and Quipu gives no particular value a meaning in source. A deployment may
/// name labels in its own configuration (for example `heavy_read_operations`).
/// Never authorization, and never a metric label.
#[must_use]
pub fn request_label(value: &str) -> bool {
    let bytes = value.as_bytes();
    (1..=REQUEST_LABEL_MAX).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes[1..].iter().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        })
}

/// Coarse size bucket logged beside an exact byte count, so request logs can
/// be grouped without parsing numbers: `<1K`, `1-8K`, `8-64K`, `>64K`
/// (binary KiB; each lower bound inclusive).
#[must_use]
pub fn bytes_class(bytes: u64) -> &'static str {
    match bytes {
        0..1024 => "<1K",
        1024..8192 => "1-8K",
        8192..65536 => "8-64K",
        _ => ">64K",
    }
}

/// The `X-Quipu-Client` value the native MCP transport stamps on every call it
/// dispatches. It replaces a caller's own value and survives the hand-off to a
/// read worker process, so it marks a native MCP request on every read route.
pub const NATIVE_MCP_CLIENT: &str = "native-mcp";

/// Whether the caller sent a usable `X-Quipu-Client` header, given its value
/// (`None` when absent or not UTF-8). The `client` label alone cannot say: a
/// missing header falls back to the User-Agent or to `unattributed`, which
/// hides untagged callers. A blank value counts as absent, as it does for the
/// label.
#[must_use]
pub fn client_header_present(value: Option<&str>) -> bool {
    value.is_some_and(|v| !v.trim().is_empty())
}

pub(crate) fn clean_declaration(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || "._-".contains(*c))
        .take(64)
        .collect()
}

/// Add bounded caller-declared host/agent metadata, never authenticated identity.
/// These values belong in logs, not high-cardinality metric labels.
#[must_use]
pub fn with_declared_attribution(log: String, host: Option<&str>, agent: Option<&str>) -> String {
    let clean = |value: Option<&str>| value.map(clean_declaration).filter(|s| !s.is_empty());
    let (host, agent) = (clean(host), clean(agent));
    if host.is_none() && agent.is_none() {
        return log;
    }
    let Ok(mut record) = serde_json::from_str::<Value>(&log) else {
        return log;
    };
    if !record.is_object() {
        return log;
    }
    if let Some(host) = host {
        record["client_host"] = json!(host);
    }
    if let Some(agent) = agent {
        record["agent"] = json!(agent);
    }
    record["attribution_source"] = json!("declared_headers");
    record.to_string()
}

/// Server-verified identity of a bearer presented on an endpoint that does
/// not require one. Attached to the response so the terminal request log can
/// attribute the request to the credential rather than to declared headers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthenticatedAttribution {
    /// Registry principal IRI, or `legacy-shared-bearer` for the shared token.
    pub principal: String,
    /// Registry credential id; absent for the shared bearer generations.
    pub credential_id: Option<String>,
}

/// Prefer a verified bearer principal over declared attribution headers.
///
/// The declared `agent`/`client_host` fields stay as declared, but
/// `attribution_source` becomes `authenticated_bearer` and `principal` carries
/// the verified identity. When a declared agent names someone other than the
/// principal, `declared_agent_mismatch` is `true`.
#[must_use]
pub fn with_authenticated_attribution(
    log: String,
    attribution: Option<&AuthenticatedAttribution>,
) -> String {
    let Some(attribution) = attribution else {
        return log;
    };
    let Ok(mut record) = serde_json::from_str::<Value>(&log) else {
        return log;
    };
    if !record.is_object() {
        return log;
    }
    record["principal"] = json!(attribution.principal);
    record["credential_id"] = json!(attribution.credential_id);
    record["attribution_source"] = json!("authenticated_bearer");
    if let Some(declared) = record.get("agent").and_then(Value::as_str) {
        record["declared_agent_mismatch"] = json!(!agent_names(declared, &attribution.principal));
    }
    record.to_string()
}

/// Whether a declared agent label names the principal: the whole IRI, or its
/// final `/`, `:` or `#` segment (`urn:crew:alice` is named by `alice`).
fn agent_names(declared: &str, principal: &str) -> bool {
    let tail = principal
        .rsplit(['/', ':', '#'])
        .find(|segment| !segment.is_empty())
        .unwrap_or(principal);
    declared == principal || declared.eq_ignore_ascii_case(tail)
}

/// Add the receiver-observed network hop without treating it as writer identity.
/// Forwarded headers are deliberately not inputs. Internal/stdio dispatch has
/// no socket peer; a reverse proxy's peer identifies the proxy, not its client.
#[must_use]
pub fn with_request_context(
    log: String,
    peer: Option<std::net::SocketAddr>,
    provenance: Option<&crate::write_provenance::RequestProvenance>,
) -> String {
    let Ok(mut record) = serde_json::from_str::<Value>(&log) else {
        return log;
    };
    if !record.is_object() {
        return log;
    }
    record["transport_peer"] = json!(peer.map(|p| p.to_string()));
    record["transport_peer_source"] = json!(if peer.is_some() {
        "socket"
    } else {
        "unavailable"
    });
    if let Some(provenance) = provenance {
        // Request declarations include refusals; this is not commit coverage.
        record["request_provenance"] = json!(provenance.completeness.as_str());
        record["request_provenance_missing"] = json!(provenance.missing);
    }
    record.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_class_boundaries_are_inclusive_lower_bounds() {
        for (bytes, class) in [
            (0, "<1K"),
            (1023, "<1K"),
            (1024, "1-8K"),
            (8191, "1-8K"),
            (8192, "8-64K"),
            (65535, "8-64K"),
            (65536, ">64K"),
            (u64::MAX, ">64K"),
        ] {
            assert_eq!(bytes_class(bytes), class, "{bytes}");
        }
    }

    #[test]
    fn client_header_present_only_for_a_nonblank_value() {
        assert!(client_header_present(Some("seeds")));
        assert!(!client_header_present(None));
        assert!(!client_header_present(Some("")));
        assert!(!client_header_present(Some("  \t")));
    }

    #[test]
    fn socket_observation_does_not_authenticate_declared_identity() {
        let log =
            with_declared_attribution("{}".into(), Some("claimed-host"), Some("claimed-agent"));
        let peer = "127.0.0.1:12345".parse().unwrap();
        let record: Value =
            serde_json::from_str(&with_request_context(log, Some(peer), None)).unwrap();
        assert_eq!(record["client_host"], "claimed-host");
        assert_eq!(record["agent"], "claimed-agent");
        assert_eq!(record["attribution_source"], "declared_headers");
        assert_eq!(record["transport_peer"], "127.0.0.1:12345");
        assert_eq!(record["transport_peer_source"], "socket");
        assert!(record.get("authorization").is_none());
    }

    #[test]
    fn missing_transport_context_is_explicit_without_guessing_a_peer() {
        let record: Value =
            serde_json::from_str(&with_request_context("{}".into(), None, None)).unwrap();
        assert!(record["transport_peer"].is_null());
        assert_eq!(record["transport_peer_source"], "unavailable");
        assert!(record.get("agent").is_none());
        assert_eq!(with_request_context("[]".into(), None, None), "[]");
    }

    #[test]
    fn missing_field_names_do_not_expose_values_or_claim_a_commit() {
        let provenance = crate::write_provenance::RequestProvenance::classify(
            "seeds",
            "/update",
            [Some("a"), Some("codex"), Some("h"), Some("s"), None],
        );
        let record: Value =
            serde_json::from_str(&with_request_context("{}".into(), None, Some(&provenance)))
                .unwrap();
        assert_eq!(record["request_provenance"], "partial");
        assert_eq!(record["request_provenance_missing"], json!(["model"]));
        assert!(record.get("model").is_none());
        assert!(record.get("session").is_none());
        assert!(record.get("tx_id").is_none());
    }

    #[test]
    fn declared_attribution_is_bounded_optional_and_distinguished_from_identity() {
        assert_eq!(with_declared_attribution("{}".into(), None, None), "{}");
        let log = with_declared_attribution("{}".into(), Some("runner-a"), Some(&"x".repeat(200)));
        let record: Value = serde_json::from_str(&log).unwrap();
        assert_eq!(record["client_host"], "runner-a");
        assert_eq!(record["agent"].as_str().unwrap().len(), 64);
        assert_eq!(record["attribution_source"], "declared_headers");
        assert!(record.get("authorization").is_none());
        assert_eq!(
            with_declared_attribution("[]".into(), Some("runner-a"), None),
            "[]"
        );
    }

    #[test]
    fn authenticated_bearer_is_preferred_and_a_differing_declaration_is_flagged() {
        let declared = with_declared_attribution("{}".into(), Some("h"), Some("agent-adhoc"));
        let named = AuthenticatedAttribution {
            principal: "urn:crew:alice".into(),
            credential_id: Some("alice-1".into()),
        };
        let record: Value =
            serde_json::from_str(&with_authenticated_attribution(declared, Some(&named))).unwrap();
        assert_eq!(record["attribution_source"], "authenticated_bearer");
        assert_eq!(record["principal"], "urn:crew:alice");
        assert_eq!(record["credential_id"], "alice-1");
        assert_eq!(record["agent"], "agent-adhoc");
        assert_eq!(record["declared_agent_mismatch"], true);

        let matching = with_declared_attribution("{}".into(), None, Some("alice"));
        let record: Value =
            serde_json::from_str(&with_authenticated_attribution(matching, Some(&named))).unwrap();
        assert_eq!(record["declared_agent_mismatch"], false);

        let undeclared: Value =
            serde_json::from_str(&with_authenticated_attribution("{}".into(), Some(&named)))
                .unwrap();
        assert_eq!(undeclared["attribution_source"], "authenticated_bearer");
        assert!(undeclared.get("declared_agent_mismatch").is_none());

        let untouched = with_declared_attribution("{}".into(), None, Some("bob"));
        assert_eq!(
            with_authenticated_attribution(untouched.clone(), None),
            untouched
        );
        assert_eq!(AuthOutcome::Invalid.as_str(), "invalid");
    }

    #[test]
    fn query_shape_skips_prefix_declarations() {
        assert_eq!(
            classify_query(Some(
                "PREFIX ex: <https://example.test/> SELECT ?s WHERE { ?s ?p ?o }"
            )),
            QueryShape::Select
        );
        assert_eq!(
            classify_query(Some(
                "PREFIX select: <https://example.test/select> ASK { ?s ?p ?o }"
            )),
            QueryShape::Ask
        );
        assert_eq!(classify_query(Some("ASK { ?s ?p ?o }")), QueryShape::Ask);
        assert_eq!(classify_query(None), QueryShape::Missing);
    }

    #[test]
    fn structured_log_is_json_and_carries_bounded_usage_fields() {
        let line = structured_request_log(
            "request_complete",
            7,
            "query-first",
            "aegis-94thg",
            "POST",
            "/query",
            "/query",
            Some(200),
            Some(12),
            AuthOutcome::NotRequired,
            Some(RequestUsage {
                query_shape: QueryShape::Select,
                result_size: Some(3),
            }),
        );
        let value: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(value["client"], "query-first");
        assert_eq!(value["task"], "aegis-94thg");
        assert_eq!(value["query_shape"], "select");
        assert_eq!(value["result_size"], 3);
        assert_eq!(value["auth_outcome"], "not_required");
        assert!(value.get("authorization").is_none());
    }

    /// aegis-raq1ok.1: a failed query (a deadline 408) logs its shape, and
    /// its size as null: unknown, never 0, which would claim an empty result.
    #[test]
    fn a_failed_query_logs_its_shape_and_a_null_size() {
        let line = structured_request_log(
            "request_complete",
            8,
            "seeds",
            "unattributed",
            "POST",
            "/query",
            "/query",
            Some(408),
            Some(10_000),
            AuthOutcome::NotRequired,
            Some(RequestUsage {
                query_shape: QueryShape::Select,
                result_size: None,
            }),
        );
        let value: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(value["status"], 408);
        assert_eq!(value["query_shape"], "select");
        assert!(
            value.get("result_size").is_some_and(Value::is_null),
            "{line}"
        );
    }

    #[test]
    fn structured_log_distinguishes_bearer_generation_without_secret_material() {
        for (outcome, expected) in [
            (AuthOutcome::AuthenticatedCurrent, "authenticated_current"),
            (AuthOutcome::AuthenticatedPrevious, "authenticated_previous"),
        ] {
            let line = structured_request_log(
                "request_complete",
                8,
                "agent-adhoc",
                "aegis-ko8eck",
                "POST",
                "/episode",
                "/episode",
                Some(200),
                Some(1),
                outcome,
                None,
            );
            let value: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(value["auth_outcome"], expected);
            assert!(!line.contains("secret"));
            assert!(value.get("authorization").is_none());
        }
    }

    #[test]
    fn result_size_handles_each_public_json_shape() {
        assert_eq!(json_result_size(&json!({"count": 4, "rows": []})), 4);
        assert_eq!(json_result_size(&json!({"rows": [{}, {}]})), 2);
        assert_eq!(json_result_size(&json!({"triples": [{}, {}, {}]})), 3);
        assert_eq!(json_result_size(&json!({"result": false})), 1);
    }
}
