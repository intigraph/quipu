//! Attribution for a bearer presented where no credential is required.
//!
//! Open reads are served without a credential, but a caller that sends one
//! should be attributed to it rather than to its declared headers, and a
//! credential that fails must be visible rather than logged as `not_required`.
//! This classification never changes whether the request is served.

use super::{AuthGeneration, BearerPolicy, constant_time_eq, parse_bearer, read_auth};
use crate::request_usage::{AuthOutcome, AuthenticatedAttribution};

/// Result of checking an optional `Authorization` header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OptionalBearer {
    /// No `Authorization` header was sent.
    Absent,
    /// The header authenticated a configured credential.
    Authenticated {
        /// Which credential generation matched.
        generation: AuthGeneration,
        /// The verified identity to attribute the request to.
        attribution: AuthenticatedAttribution,
    },
    /// A header was sent and authenticates no configured credential
    /// (wrong token, expired previous token, or a non-bearer scheme).
    Invalid,
}

impl OptionalBearer {
    /// The request-log outcome for this classification.
    #[must_use]
    pub const fn outcome(&self) -> AuthOutcome {
        match self {
            Self::Absent => AuthOutcome::NotRequired,
            Self::Invalid => AuthOutcome::Invalid,
            Self::Authenticated { generation, .. } => match generation {
                AuthGeneration::Current => AuthOutcome::AuthenticatedCurrent,
                AuthGeneration::Previous => AuthOutcome::AuthenticatedPrevious,
                AuthGeneration::Named => AuthOutcome::AuthenticatedNamed,
                AuthGeneration::NotRequired => AuthOutcome::NotRequired,
                AuthGeneration::OpenWrite => AuthOutcome::OpenWrite,
            },
        }
    }
}

/// Classify an `Authorization` header on a request that needs no credential,
/// in the same precedence as a write: current, previous, then named.
#[must_use]
pub fn classify_optional_bearer(
    policy: &BearerPolicy,
    auth_header: Option<&str>,
    now_epoch_secs: u64,
) -> OptionalBearer {
    let Some(header) = auth_header else {
        return OptionalBearer::Absent;
    };
    let shared = |generation| OptionalBearer::Authenticated {
        generation,
        attribution: AuthenticatedAttribution {
            principal: "legacy-shared-bearer".to_owned(),
            credential_id: None,
        },
    };
    let presented = parse_bearer(header);
    if read_auth::bearer_matches(presented, policy.current.as_deref()) {
        return shared(AuthGeneration::Current);
    }
    if let (Some(presented), Some(previous)) = (presented, policy.previous.as_ref())
        && now_epoch_secs < previous.expires_at_epoch_secs
        && constant_time_eq(presented.as_bytes(), previous.token.as_bytes())
    {
        return shared(AuthGeneration::Previous);
    }
    if let Some(principal) = policy.named_principal(Some(header)) {
        return OptionalBearer::Authenticated {
            generation: AuthGeneration::Named,
            attribution: AuthenticatedAttribution {
                principal: principal.iri,
                credential_id: Some(principal.credential_id),
            },
        };
    }
    OptionalBearer::Invalid
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn policy() -> BearerPolicy {
        let registry = crate::crew_credentials::CredentialRegistry::parse(
            serde_json::json!({"version": 1, "credentials": [{
                "credential_id": "alice-1", "principal": "urn:crew:alice",
                "audience": "quipu",
                "token_sha256": format!("{:x}", Sha256::digest(b"alice-fixture")),
            }]})
            .to_string()
            .as_bytes(),
            "quipu",
        )
        .unwrap();
        BearerPolicy::new(
            Some("current-fixture".into()),
            Some("previous-fixture".into()),
            Some(100),
            1,
        )
        .unwrap()
        .with_named(registry)
    }

    #[test]
    fn absent_header_stays_not_required() {
        let result = classify_optional_bearer(&policy(), None, 1);
        assert_eq!(result, OptionalBearer::Absent);
        assert_eq!(result.outcome(), AuthOutcome::NotRequired);
    }

    #[test]
    fn named_bearer_is_attributed_to_its_principal() {
        let result = classify_optional_bearer(&policy(), Some("Bearer alice-fixture"), 1);
        assert_eq!(result.outcome(), AuthOutcome::AuthenticatedNamed);
        let OptionalBearer::Authenticated { attribution, .. } = result else {
            panic!("named bearer must authenticate");
        };
        assert_eq!(attribution.principal, "urn:crew:alice");
        assert_eq!(attribution.credential_id.as_deref(), Some("alice-1"));
    }

    #[test]
    fn shared_generations_are_distinguished() {
        let current = classify_optional_bearer(&policy(), Some("Bearer current-fixture"), 1);
        assert_eq!(current.outcome(), AuthOutcome::AuthenticatedCurrent);
        let previous = classify_optional_bearer(&policy(), Some("Bearer previous-fixture"), 1);
        assert_eq!(previous.outcome(), AuthOutcome::AuthenticatedPrevious);
        let OptionalBearer::Authenticated { attribution, .. } = previous else {
            panic!("previous bearer must authenticate inside its window");
        };
        assert_eq!(attribution.principal, "legacy-shared-bearer");
        assert_eq!(attribution.credential_id, None);
    }

    #[test]
    fn a_failed_credential_is_invalid_not_anonymous() {
        for header in ["Bearer wrong", "Bearer ", "Basic YWxpY2U6eA==", "garbage"] {
            let result = classify_optional_bearer(&policy(), Some(header), 1);
            assert_eq!(result, OptionalBearer::Invalid, "{header}");
            assert_eq!(result.outcome(), AuthOutcome::Invalid);
        }
        // The previous bearer past its absolute expiry no longer authenticates.
        assert_eq!(
            classify_optional_bearer(&policy(), Some("Bearer previous-fixture"), 100),
            OptionalBearer::Invalid
        );
    }

    #[test]
    fn an_open_server_still_verifies_named_and_flags_unknown_bearers() {
        let open = BearerPolicy::new(None, None, None, 1).unwrap();
        assert_eq!(
            classify_optional_bearer(&open, Some("Bearer anything"), 1),
            OptionalBearer::Invalid
        );
    }
}
