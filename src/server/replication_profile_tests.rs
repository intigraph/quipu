//! Startup admission of the legacy and scoped replication registries.
use quipu::config::ServerConfig;
use quipu::http_auth::BearerPolicy;
use quipu::read_authorization::OwnerReadPolicy;
use quipu::read_authorization::profile::{ScopedReadConfig, ScopedReplicationConfig};
use serde_json::json;
use sha2::{Digest, Sha256};

struct Fixture {
    _dir: tempfile::TempDir,
    legacy: String,
    scoped: String,
    policy: String,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name).display().to_string();
        let (legacy, scoped, policy) = (path("legacy.json"), path("scoped.json"), path("p.db"));
        OwnerReadPolicy::open(&policy, "urn:owner").unwrap();
        Self {
            _dir: dir,
            legacy,
            scoped,
            policy,
        }
    }

    fn write(path: &str, entries: &[(&str, &str, &str)]) {
        let credentials: Vec<_> = entries
            .iter()
            .map(|(id, token, principal)| {
                json!({"credential_id": id, "principal": principal, "audience": "quipu",
                    "token_sha256": format!("{:x}", Sha256::digest(token.as_bytes()))})
            })
            .collect();
        std::fs::write(
            path,
            json!({"version":1,"credentials":credentials}).to_string(),
        )
        .unwrap();
    }

    fn config(&self, legacy: bool, scoped: bool) -> ServerConfig {
        ServerConfig {
            replication_credentials_file: legacy.then(|| self.legacy.clone()),
            scoped_replication: scoped.then(|| ScopedReplicationConfig {
                shape_scopes: Default::default(),
                credentials_file: self.scoped.clone(),
                policy: ScopedReadConfig {
                    policy_path: self.policy.clone(),
                    owner: "urn:owner".into(),
                },
            }),
            ..Default::default()
        }
    }
}

fn writer() -> BearerPolicy {
    BearerPolicy::new(Some("writer-fixture".into()), None, None, 1).unwrap()
}

const LEGACY: Option<&str> = Some("Bearer legacy-token");
const SCOPED: Option<&str> = Some("Bearer scoped-token");

#[test]
fn a_single_registry_keeps_its_existing_semantics() {
    let f = Fixture::new();
    Fixture::write(&f.legacy, &[("legacy", "legacy-token", "urn:standby")]);
    Fixture::write(&f.scoped, &[("scoped", "scoped-token", "urn:relay")]);

    let legacy = super::replication_policy(&f.config(true, false), writer()).unwrap();
    assert!(legacy.scoped_replication().is_none());
    assert_eq!(
        legacy.replication_principal(LEGACY).unwrap().iri,
        "urn:standby"
    );
    assert!(legacy.scoped_replication_principal(LEGACY).is_none());
    assert!(legacy.replication_principal(SCOPED).is_none());

    let scoped = super::replication_policy(&f.config(false, true), writer()).unwrap();
    let (_, registry) = scoped.scoped_replication().unwrap();
    assert_eq!(registry.len(), 1);
    assert_eq!(
        scoped.scoped_replication_principal(SCOPED).unwrap().iri,
        "urn:relay"
    );
    assert!(scoped.replication_principal(SCOPED).is_some());
    assert!(scoped.replication_principal(LEGACY).is_none());

    // Neither configured: the policy is returned unchanged.
    let none = super::replication_policy(&f.config(false, false), writer()).unwrap();
    assert!(none.replication_principal(LEGACY).is_none());
    assert!(none.scoped_replication().is_none());
}

#[test]
fn disjoint_registries_start_and_authenticate_against_exactly_one() {
    let f = Fixture::new();
    Fixture::write(&f.legacy, &[("legacy", "legacy-token", "urn:standby")]);
    Fixture::write(&f.scoped, &[("scoped", "scoped-token", "urn:relay")]);
    let both = super::replication_policy(&f.config(true, true), writer()).unwrap();
    let (_, registry) = both.scoped_replication().unwrap();
    assert!(registry.authenticate(LEGACY).is_none());
    assert!(both.scoped_replication_principal(LEGACY).is_none());
    assert_eq!(
        both.replication_principal(LEGACY).unwrap().iri,
        "urn:standby"
    );
    assert_eq!(
        both.scoped_replication_principal(SCOPED).unwrap().iri,
        "urn:relay"
    );
    // Replication bearers still cannot satisfy ordinary write authentication.
    for header in [LEGACY, SCOPED] {
        let auth = quipu::http_auth::authorize_bearers(true, false, &both, header, 1);
        assert_eq!(
            auth.decision,
            quipu::http_auth::AccessDecision::Unauthorized
        );
    }
}

#[test]
fn a_principal_in_both_registries_refuses_startup_naming_it_and_both_sources() {
    let f = Fixture::new();
    Fixture::write(&f.legacy, &[("legacy", "legacy-token", "urn:shared")]);
    Fixture::write(&f.scoped, &[("scoped", "scoped-token", "urn:shared")]);
    let Err(reason) = super::replication_policy(&f.config(true, true), writer()) else {
        panic!("a shared principal must refuse startup");
    };
    assert!(reason.contains("urn:shared"), "{reason}");
    assert!(reason.contains(&f.legacy), "{reason}");
    assert!(reason.contains(&f.scoped), "{reason}");
    assert!(!reason.contains("legacy-token") && !reason.contains("scoped-token"));

    // A shared credential id or verifier refuses too, whatever the principal.
    Fixture::write(&f.scoped, &[("legacy", "scoped-token", "urn:relay")]);
    assert!(super::replication_policy(&f.config(true, true), writer()).is_err());
    Fixture::write(&f.scoped, &[("scoped", "legacy-token", "urn:relay")]);
    assert!(super::replication_policy(&f.config(true, true), writer()).is_err());
    // And one unusable registry refuses the pair.
    Fixture::write(&f.scoped, &[]);
    assert!(super::replication_policy(&f.config(true, true), writer()).is_err());
}
