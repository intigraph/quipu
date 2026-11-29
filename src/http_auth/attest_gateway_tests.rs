use super::*;
use crate::crew_credentials::CredentialRegistry;
use sha2::{Digest, Sha256};

fn registry(token: &str) -> CredentialRegistry {
    CredentialRegistry::parse(
        &serde_json::to_vec(&serde_json::json!({"version":1,"credentials":[{
            "credential_id":"gateway-v1","principal":"urn:test:gateway","audience":"quipu",
            "token_sha256":format!("{:x}",Sha256::digest(token.as_bytes()))
        }]}))
        .unwrap(),
        "quipu",
    )
    .unwrap()
}

#[test]
fn gateway_credential_never_authorizes_another_route_or_route_less_call() {
    let policy = BearerPolicy::new(Some("fixture-operator".into()), None, None, 0)
        .unwrap()
        .with_attest_gateways(registry("fixture-gateway"))
        .unwrap();
    for route in WRITE_ENDPOINTS.iter().chain(READ_ENDPOINTS) {
        let allowed = matches!(*route, "/attest/challenge" | "/attest/commit");
        assert_eq!(
            authorize_http_bearers(
                route,
                "POST",
                false,
                &policy,
                Some("Bearer fixture-gateway"),
                1
            )
            .decision,
            if allowed {
                AccessDecision::Allow
            } else {
                AccessDecision::Unauthorized
            },
            "{route}"
        );
        assert_eq!(
            authorize_http_bearers(
                route,
                "GET",
                false,
                &policy,
                Some("Bearer fixture-gateway"),
                1
            )
            .decision,
            AccessDecision::Unauthorized
        );
    }
    assert_eq!(
        authorize_bearers(true, false, &policy, Some("Bearer fixture-gateway"), 1).decision,
        AccessDecision::Unauthorized
    );
    assert_eq!(
        authorize_http_bearers(
            "/attest/commit",
            "POST",
            true,
            &policy,
            Some("Bearer fixture-gateway"),
            1
        )
        .decision,
        AccessDecision::ReadOnly
    );
    assert_eq!(
        authorize_http_bearers(
            "/update",
            "POST",
            false,
            &policy,
            Some("Bearer fixture-operator"),
            1
        )
        .decision,
        AccessDecision::Allow
    );
}

#[test]
fn gateway_requires_separate_nonempty_registry_and_config_is_off() {
    assert!(
        crate::config::ServerConfig::default()
            .attest_gateway_credentials_file
            .is_none()
    );
    let base = || BearerPolicy::new(Some("fixture-operator".into()), None, None, 0).unwrap();
    assert!(
        base()
            .with_attest_gateways(CredentialRegistry::default())
            .is_err()
    );
    assert!(
        base()
            .with_attest_gateways(registry("fixture-operator"))
            .is_err()
    );
    assert!(
        base()
            .with_named(registry("fixture-gateway"))
            .with_attest_gateways(registry("fixture-gateway"))
            .is_err()
    );
    assert!(
        base()
            .with_scoped_writers(registry("fixture-gateway"))
            .unwrap()
            .with_attest_gateways(registry("fixture-gateway"))
            .is_err()
    );
    assert!(
        BearerPolicy::new(None, None, None, 0)
            .unwrap()
            .with_attest_gateways(registry("fixture-gateway"))
            .is_err()
    );
}
