//! Additive, audience-bound credential identity. Registries contain verifiers,
//! never bearer plaintext. Existing shared authentication is a separate policy.

use std::collections::HashSet;

use serde::Deserialize;
use sha2::{Digest, Sha256};

/// Identity established by possession of an administrator-issued credential.
/// This does not attest which person/process actually possessed the credential.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrewPrincipal {
    pub iri: String,
    pub credential_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RegistryFile {
    version: u32,
    credentials: Vec<Credential>,
}

#[derive(Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Credential {
    credential_id: String,
    principal: String,
    audience: String,
    token_sha256: String,
    #[serde(default, deserialize_with = "present")]
    read_only: Option<bool>,
    #[serde(default, deserialize_with = "present")]
    grant: Option<PredicateGrant>,
}

/// A validated immutable snapshot. A caller can replace its active registry only
/// after construction succeeds, retaining the previous snapshot on any failure.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct CredentialRegistry {
    credentials: Vec<Credential>,
}

#[derive(Clone, Copy)]
enum RegistryKind {
    Ordinary,
    Named,
    ScopedWriter,
}

impl CredentialRegistry {
    /// Parse a bounded registry for a single service. Error strings never include
    /// file contents: even a misplaced plaintext token must not leak in a parser
    /// diagnostic. Issuance checks the principal against the operator's graph;
    /// loading checks syntax only and does not make a network request.
    pub fn parse(bytes: &[u8], audience: &str) -> Result<Self, &'static str> {
        Self::parse_registry(bytes, audience, RegistryKind::Ordinary)
    }

    /// Parse the server's named registry, which may also contain readers.
    pub fn parse_named(bytes: &[u8], audience: &str) -> Result<Self, &'static str> {
        Self::parse_registry(bytes, audience, RegistryKind::Named)
    }

    /// Parse the dedicated writer registry, allowing predicate-bound credentials.
    pub fn parse_scoped(bytes: &[u8], audience: &str) -> Result<Self, &'static str> {
        Self::parse_registry(bytes, audience, RegistryKind::ScopedWriter)
    }

    fn parse_registry(
        bytes: &[u8],
        audience: &str,
        kind: RegistryKind,
    ) -> Result<Self, &'static str> {
        if bytes.len() > 1024 * 1024 {
            return Err("credential registry exceeds one MiB");
        }
        let file: RegistryFile =
            serde_json::from_slice(bytes).map_err(|_| "invalid credential registry JSON")?;
        if file.version != 1 {
            return Err("unsupported credential registry version");
        }
        if file.credentials.len() > 1024 {
            return Err("credential registry exceeds 1024 entries");
        }
        let mut ids = HashSet::new();
        let mut hashes = HashSet::new();
        for c in &file.credentials {
            if c.read_only.is_some() && !matches!(kind, RegistryKind::Named) {
                return Err("read_only belongs only in the named registry");
            }
            if let Some(grant) = &c.grant
                && (!matches!(kind, RegistryKind::ScopedWriter) || !grant.valid())
            {
                return Err("invalid or misplaced predicate grant");
            }
            if c.credential_id.is_empty()
                || c.credential_id.len() > 128
                || !c
                    .credential_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            {
                return Err("invalid credential identifier");
            }
            if c.principal.len() > 2048 || oxrdf::NamedNode::new(&c.principal).is_err() {
                return Err("principal must be an absolute IRI of at most 2048 bytes");
            }
            if audience.is_empty() || c.audience != audience {
                return Err("credential audience does not match this service");
            }
            if c.token_sha256.len() != 64
                || !c
                    .token_sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err("credential verifier must be lowercase SHA-256 hex");
            }
            if !ids.insert(&c.credential_id) || !hashes.insert(&c.token_sha256) {
                return Err("duplicate credential identifier or verifier");
            }
        }
        Ok(Self {
            credentials: file.credentials,
        })
    }

    /// Resolve a bearer to its registry-bound identity. Scan every verifier so
    /// lookup does not reveal which registry position matched. No caller-supplied
    /// actor, task, source, or identity header participates in this decision.
    #[must_use]
    pub fn authenticate(&self, header: Option<&str>) -> Option<CrewPrincipal> {
        self.lookup(header).map(|c| CrewPrincipal {
            iri: c.principal.clone(),
            credential_id: c.credential_id.clone(),
        })
    }

    pub(crate) fn is_read_only(&self, header: Option<&str>) -> bool {
        self.lookup(header)
            .is_some_and(|c| c.read_only == Some(true))
    }

    fn lookup(&self, header: Option<&str>) -> Option<&Credential> {
        let token = crate::http_auth::parse_bearer(header?)?;
        // The issuer uses 32 random bytes encoded as 64 hex characters. Accept
        // other nonempty opaque presentations for verification without echoing
        // them; hashing does not turn a low-entropy password into a safe token.
        if token.len() > 4096 {
            return None;
        }
        let digest = format!("{:x}", Sha256::digest(token.as_bytes()));
        let mut matched = None;
        for c in &self.credentials {
            let difference = digest
                .bytes()
                .zip(c.token_sha256.bytes())
                .fold(0u8, |diff, (a, b)| diff | (a ^ b));
            if difference == 0 {
                matched = Some(c);
            }
        }
        matched
    }

    pub(crate) fn uses_class_graph(&self, graph: &str) -> bool {
        self.credentials.iter().any(|credential| {
            credential
                .grant
                .as_ref()
                .and_then(|g| g.class_graph.as_deref())
                == Some(graph)
        })
    }

    pub(crate) fn predicate_grant(&self, id: &str) -> Option<&PredicateGrant> {
        self.credentials
            .iter()
            .find(|c| c.credential_id == id)?
            .grant
            .as_ref()
    }

    /// Whether an ordinary credential names this principal for graph enrollment.
    #[must_use]
    pub fn lists_principal(&self, principal: &str) -> bool {
        self.credentials
            .iter()
            .any(|c| c.grant.is_none() && c.principal == principal)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.credentials.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.credentials.is_empty()
    }

    /// The first principal IRI that both registries list, if any.
    #[must_use]
    pub fn shared_principal(&self, other: &Self) -> Option<&str> {
        self.credentials
            .iter()
            .map(|c| c.principal.as_str())
            .find(|principal| other.lists_principal(principal))
    }

    /// A restricted verifier must not also appear in a more privileged registry.
    #[must_use]
    pub fn overlaps(&self, other: &Self) -> bool {
        self.credentials.iter().any(|a| {
            other
                .credentials
                .iter()
                .any(|b| a.token_sha256 == b.token_sha256 || a.credential_id == b.credential_id)
        })
    }
}

// Explicit null must never select the default credential or class scope.
fn present<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

/// A credential-local grant, accepted only in the scoped writer registry.
#[derive(Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PredicateGrant {
    kind: GrantKind,
    pub(crate) predicate: String,
    pub(crate) subject_classes: Vec<String>,
    #[serde(default, deserialize_with = "present")]
    pub(crate) class_graph: Option<String>,
    pub(crate) datatype: Datatype,
}

#[derive(Clone, Deserialize, PartialEq, Eq)]
enum GrantKind {
    #[serde(rename = "predicate-cas")]
    PredicateCas,
}

#[derive(Clone, Deserialize, PartialEq, Eq)]
pub(crate) enum Datatype {
    #[serde(rename = "http://www.w3.org/2001/XMLSchema#dateTime")]
    DateTime,
    #[serde(rename = "http://www.w3.org/2001/XMLSchema#string")]
    String,
}

impl PredicateGrant {
    fn valid(&self) -> bool {
        let iri = |s: &String| s.len() <= 2048 && oxrdf::NamedNode::new(s).is_ok();
        iri(&self.predicate)
            && self.predicate != crate::namespace::RDF_TYPE
            && (1..=64).contains(&self.subject_classes.len())
            && self
                .class_graph
                .as_ref()
                .is_none_or(|g| iri(g) && g != crate::schema::ROOT_GRAPH_IRI)
            && self.subject_classes.iter().all(iri)
    }
}

#[cfg(test)]
mod tests;
