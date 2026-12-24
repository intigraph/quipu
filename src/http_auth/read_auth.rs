//! Opt-in store credential checks for reads on writable servers.
use super::BearerPolicy;

/// Authentication mode for ordinary read requests.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadAuth {
    /// Preserve open ordinary reads.
    #[default]
    Open,
    /// Require this store's shared or named credential.
    Bearer,
}

/// Constant-time comparison of a presented bearer with the configured one.
pub(super) fn bearer_matches(presented: Option<&str>, current: Option<&str>) -> bool {
    presented
        .zip(current)
        .is_some_and(|(p, c)| super::constant_time_eq(p.as_bytes(), c.as_bytes()))
}

impl BearerPolicy {
    /// Validate and install the default-off read credential policy.
    pub fn with_read_auth(
        mut self,
        config: &crate::config::ServerConfig,
    ) -> Result<Self, &'static str> {
        let mut seen = std::collections::HashSet::new();
        for path in &config.read_auth_exempt_paths {
            if !matches!(path.as_str(), "/health" | "/version") || !seen.insert(path) {
                return Err("read auth exceptions must be unique exact /health or /version reads");
            }
        }
        if config.read_auth == ReadAuth::Bearer {
            if config.scoped_reads.is_some() || config.replica.is_some() || config.relay.is_some() {
                return Err(
                    "bearer read auth cannot be combined with scoped reads, replica or relay",
                );
            }
            if self.current.as_deref().is_none_or(str::is_empty) && self.named.is_empty() {
                return Err("bearer read auth requires a shared bearer or named credentials");
            }
            self.read_requires_credential = true;
        }
        self.read_auth_exempt_paths = config.read_auth_exempt_paths.clone();
        Ok(self)
    }

    pub(super) fn read_is_exempt(&self, path: &str, method: &str) -> bool {
        self.read_requires_credential
            && (method == "OPTIONS"
                || (matches!(method, "GET" | "HEAD")
                    && self.read_auth_exempt_paths.iter().any(|p| p == path)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_auth::{
        AccessDecision, AuthGeneration, authorize_bearers, authorize_http_bearers,
    };

    fn config() -> crate::config::ServerConfig {
        crate::config::ServerConfig {
            read_auth: ReadAuth::Bearer,
            ..Default::default()
        }
    }

    #[test]
    fn protected_reads_match_current_previous_and_expiry_on_read_only_too() {
        let policy = BearerPolicy::new(Some("own".into()), Some("old".into()), Some(20), 1)
            .unwrap()
            .with_read_auth(&config())
            .unwrap();
        for read_only in [false, true] {
            for path in [
                "/query",
                "/watermark",
                "/validate",
                "/stats",
                "/search",
                "/entity",
            ] {
                for header in [None, Some("Bearer other")] {
                    assert_eq!(
                        authorize_http_bearers(path, "POST", read_only, &policy, header, 2)
                            .decision,
                        AccessDecision::Unauthorized
                    );
                }
                for (token, generation) in [
                    ("own", AuthGeneration::Current),
                    ("old", AuthGeneration::Previous),
                ] {
                    assert_eq!(
                        authorize_http_bearers(
                            path,
                            "POST",
                            read_only,
                            &policy,
                            Some(&format!("Bearer {token}")),
                            2
                        )
                        .generation,
                        Some(generation)
                    );
                }
            }
            assert_eq!(
                authorize_bearers(false, read_only, &policy, Some("Bearer old"), 20).decision,
                AccessDecision::Unauthorized
            );
        }
        assert_eq!(
            authorize_bearers(true, true, &policy, None, 2).decision,
            AccessDecision::ReadOnly
        );
        for method in ["GET", "HEAD", "OPTIONS"] {
            assert_eq!(
                authorize_http_bearers("/health", method, false, &policy, None, 2).decision,
                AccessDecision::Allow
            );
        }
        assert_eq!(
            authorize_http_bearers("/health", "POST", false, &policy, None, 2).decision,
            AccessDecision::Unauthorized
        );
        assert_eq!(
            authorize_http_bearers("/health/", "GET", false, &policy, None, 2).decision,
            AccessDecision::Unauthorized
        );
    }

    #[test]
    fn configuration_refuses_missing_authority_and_bad_exemptions() {
        assert!(
            BearerPolicy::new(None, None, None, 1)
                .unwrap()
                .with_read_auth(&config())
                .is_err()
        );
        for paths in [vec!["/query"], vec!["/health", "/health"], vec!["/*"]] {
            let mut cfg = config();
            cfg.read_auth_exempt_paths = paths.into_iter().map(str::to_owned).collect();
            assert!(
                BearerPolicy::new(Some("own".into()), None, None, 1)
                    .unwrap()
                    .with_read_auth(&cfg)
                    .is_err()
            );
        }
    }

    #[test]
    fn incompatible_profiles_are_rejected() {
        let mut cfg = config();
        cfg.replica = Some(crate::config::ReplicaConfig {
            primary_url: "https://example.org".into(),
            expected_store_id: None,
        });
        assert!(
            BearerPolicy::new(Some("own".into()), None, None, 1)
                .unwrap()
                .with_read_auth(&cfg)
                .is_err()
        );
        cfg.replica = None;
        cfg.scoped_reads = Some(crate::read_authorization::profile::ScopedReadConfig {
            policy_path: "fixture.db".into(),
            owner: "urn:test:owner".into(),
        });
        assert!(
            BearerPolicy::new(Some("own".into()), None, None, 1)
                .unwrap()
                .with_read_auth(&cfg)
                .is_err()
        );
        cfg.scoped_reads = None;
        cfg.relay = Some(crate::config::RelayConfig {
            max_staleness_ms: None,
            upstream_url: "https://example.org".into(),
            upstream_credential_file: None,
            upstream_store_id: "fixture".into(),
            upstream_key: "fixture".into(),
            graphs: vec![],
            context_graphs: vec![],
            request_shapes: true,
        });
        assert!(
            BearerPolicy::new(Some("own".into()), None, None, 1)
                .unwrap()
                .with_read_auth(&cfg)
                .is_err()
        );
    }

    #[test]
    fn named_only_reads_require_identity_without_closing_legacy_writes() {
        use sha2::{Digest, Sha256};
        let bytes = serde_json::to_vec(&serde_json::json!({"version":1,"credentials":[{
            "credential_id":"fixture", "principal":"urn:test:reader", "audience":"quipu",
            "token_sha256":format!("{:x}", Sha256::digest(b"named"))
        }]}))
        .unwrap();
        let registry = crate::crew_credentials::CredentialRegistry::parse(&bytes, "quipu").unwrap();
        let policy = BearerPolicy::new(None, None, None, 1)
            .unwrap()
            .with_named(registry)
            .with_read_auth(&config())
            .unwrap();
        assert_eq!(
            authorize_bearers(false, false, &policy, None, 2).decision,
            AccessDecision::Unauthorized
        );
        assert_eq!(
            authorize_bearers(false, true, &policy, Some("Bearer named"), 2).generation,
            Some(AuthGeneration::Named)
        );
        assert_eq!(
            authorize_bearers(true, false, &policy, None, 2).generation,
            Some(AuthGeneration::OpenWrite)
        );
    }
}
