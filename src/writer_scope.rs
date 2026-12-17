//! Exact, owner-enrolled machine write authority. This is not a read grant or
//! a human attestation. Only the HTTP authentication adapter enters this lane.
use std::cell::RefCell;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{Error, Result, Store};
mod append;
mod audit;
pub mod cas;
pub use append::AppendScope;
pub(crate) use append::{check_append, restricted};
pub(crate) use audit::{Audit, defer_refusal, defer_verdicts};

/// Operations are deliberately closed: other mutation routes are refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WriteOperation {
    Update,
    Episode,
    Knot,
    Set,
    EntityRefMint,
    /// Native fluent observation append, on the granted graph only.
    FluentAppend,
    /// Append-only knot writes bound to the grant's `append_scope`: asserted
    /// predicates from its allow-list on subjects under its prefix, nothing
    /// else. It carries no route of its own; it narrows `/knot`.
    CommentAppend,
    /// Conditional additions with server-managed metadata.
    Cas,
}

impl WriteOperation {
    #[must_use]
    pub fn for_route(route: &str) -> Option<Self> {
        match route {
            "/cas" => Some(Self::Cas),
            "/update" => Some(Self::Update),
            "/episode" => Some(Self::Episode),
            // aegis-4qv.9.1: owner knots and their seal are Knot writes on the
            // owner graph; the durable owner layer checks the grant before it
            // admits or seals an attempt.
            "/knot" | "/owner/knot" | "/owner/knot/seal" => Some(Self::Knot),
            "/set" => Some(Self::Set),
            "/entity_ref" => Some(Self::EntityRefMint),
            "/fluent/observations" => Some(Self::FluentAppend),
            _ => None,
        }
    }

    /// Whether a grant holding `self` may serve a request for `requested`.
    #[must_use]
    pub(crate) fn admits(self, requested: Self) -> bool {
        self == requested
            || (self == Self::Update && requested == Self::Cas)
            || (self == Self::Knot && requested == Self::CommentAppend)
    }
}

/// A local registry instance, not a caller-provided creation timestamp. Pins
/// change on registry replacement, deletion/recreation AND relabelling.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphInstance {
    pub store_id: String,
    pub graph: String,
    pub generation: String,
}

/// Owner-local policy. A revision is immutable; withdrawal is a newer revoked
/// revision. Policy tables are excluded from shares, RDF and HTTP enrollment.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WriteGrant {
    pub version: u32,
    pub id: String,
    pub principal: String,
    pub credential_id: String,
    pub instance: GraphInstance,
    pub operations: std::collections::BTreeSet<WriteOperation>,
    pub valid_from: u64,
    pub valid_until: u64,
    pub revision: u64,
    pub revoked: bool,
    /// Absent on existing grants. Mint-only enrollment binds all selectors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mint_scope: Option<MintScope>,
    /// Required with, and only with, `comment_append`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub append_scope: Option<AppendScope>,
    /// Required exclusively for a CAS grant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cas_scope: Option<cas::CasScope>,
}

/// Exact owner-enrolled allocation selectors, in addition to the graph instance.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MintScope {
    pub namespace: String,
    pub base_iri: String,
    pub types: std::collections::BTreeSet<String>,
}

pub(crate) fn denied() -> Error {
    Error::PolicyDenied("scoped writer denied".into())
}

impl WriteGrant {
    /// Principal/graph/validity selection shared with the read-side contract.
    /// Operation, credential, store and graph-instance checks remain separate.
    #[must_use]
    pub fn permits(
        &self,
        principal: &str,
        requested: &std::collections::BTreeSet<String>,
        now: u64,
    ) -> bool {
        let graphs = std::collections::BTreeSet::from([self.instance.graph.clone()]);
        crate::grant_scope::GrantScope {
            principal: &self.principal,
            graphs: &graphs,
            valid_from: self.valid_from,
            valid_until: self.valid_until,
            revoked: self.revoked,
        }
        .permits(principal, requested, now)
    }

    pub(crate) fn validate(&self) -> Result<()> {
        if self.operations.contains(&WriteOperation::EntityRefMint) {
            let scope = self.mint_scope.as_ref().ok_or_else(denied)?;
            if self.operations.len() != 1
                || scope.namespace.is_empty()
                || scope.namespace.len() > 128
                || scope.base_iri.len() > 2048
                || oxrdf::NamedNode::new(&scope.base_iri).is_err()
                || scope.types.is_empty()
                || scope.types.len() > 64
                || scope
                    .types
                    .iter()
                    .any(|kind| kind.len() > 2048 || oxrdf::NamedNode::new(kind).is_err())
            {
                return Err(denied());
            }
        } else if self.mint_scope.is_some() {
            return Err(denied());
        }
        append::validate(self)?;
        cas::validate(self)?;
        if self.version != 1
            || self.id.is_empty()
            || self.id.len() > 128
            || self.principal.len() > 2048
            || oxrdf::NamedNode::new(&self.principal).is_err()
            || self.credential_id.is_empty()
            || self.credential_id.len() > 128
            || self.operations.is_empty()
            || self.valid_from >= self.valid_until
            || self.valid_until > i64::MAX as u64
            || self.revision == 0
            || self.revision > i64::MAX as u64
            || self.instance.graph.len() > 2048
            || oxrdf::NamedNode::new(&self.instance.graph).is_err()
            || self.instance.store_id.is_empty()
            || self.instance.generation.len() != 64
            || !self
                .instance
                .generation
                .bytes()
                .all(|b| b.is_ascii_hexdigit())
        {
            return Err(denied());
        }
        Ok(())
    }
}

/// The authenticated class is created by the server, never a request header.
#[must_use]
pub fn is_scoped_request() -> bool {
    crate::transaction_auth::current_identity()
        .is_some_and(|i| i.auth_class == "scoped_named_bearer")
}

pub(crate) struct Capability {
    pub principal: String,
    pub credential_id: String,
    pub instances: BTreeMap<i64, GraphInstance>,
    pub expires: u64,
    pub authorized_at: u64,
    pub audit: std::sync::Arc<std::sync::Mutex<Audit>>,
    pub mint_scopes: BTreeMap<i64, Vec<MintScope>>,
    pub cas: Option<cas::Authority>,
    /// Graphs covered ONLY by append-scoped grants. Every write to one of
    /// these must pass `check_append`; other write paths refuse it.
    pub append_scopes: BTreeMap<i64, Vec<AppendScope>>,
}

/// Called before entropy, key derivation, convergence or RDF mutation.
pub(crate) fn check_mint(
    store: &Store,
    graph: i64,
    namespace: &str,
    base_iri: &str,
    kind: &str,
) -> Result<()> {
    if !is_scoped_request() {
        return Ok(());
    }
    check(store, graph)?;
    CAPABILITY.with(|slot| {
        let slot = slot.borrow();
        let scope = slot
            .as_ref()
            .and_then(|cap| cap.mint_scopes.get(&graph))
            .ok_or_else(denied)?;
        if !scope.iter().any(|scope| {
            scope.namespace == namespace && scope.base_iri == base_iri && scope.types.contains(kind)
        }) {
            return Err(denied());
        }
        Ok(())
    })
}

thread_local! {
    static CAPABILITY: RefCell<Option<Capability>> = const { RefCell::new(None) };
}

pub(crate) fn scoped<T>(capability: Capability, work: impl FnOnce() -> T) -> T {
    struct Restore(Option<Capability>);
    impl Drop for Restore {
        fn drop(&mut self) {
            CAPABILITY.with(|slot| {
                slot.replace(self.0.take());
            });
        }
    }
    let _restore = Restore(CAPABILITY.with(|slot| slot.replace(Some(capability))));
    work()
}

/// True only while `Store::with_writer_scope` holds its own outermost
/// BEGIN IMMEDIATE for this request with an installed capability. A v2 knot
/// ticket accepts that transaction as its commit boundary (aegis-4qv.9.1).
pub(crate) fn in_scoped_transaction(store: &Store) -> bool {
    is_scoped_request()
        && !store.conn.is_autocommit()
        && CAPABILITY.with(|slot| slot.borrow().is_some())
}

/// Backstop for every normal graph transaction, including derived/retracted
/// writes. Missing capability never falls back to unattributed authority.
/// An append-scoped graph is refused here: only `check_append`, which sees
/// the datums, may admit a write to it.
pub(crate) fn check(store: &Store, graph: i64) -> Result<()> {
    if append::restricted(graph) || cas::restricted() {
        return Err(denied());
    }
    check_capability(store, graph)
}

/// Identity, expiry and graph-instance recheck without the append refusal,
/// for the outer commit and for `check_append` after its datum checks.
pub(crate) fn check_capability(store: &Store, graph: i64) -> Result<()> {
    if !is_scoped_request() {
        return Ok(());
    }
    let identity = crate::transaction_auth::current_identity().ok_or_else(denied)?;
    CAPABILITY.with(|slot| {
        let slot = slot.borrow();
        let cap = slot.as_ref().ok_or_else(denied)?;
        let now = crate::time::epoch_secs();
        if identity.principal != cap.principal
            || identity.credential_id.as_deref() != Some(&cap.credential_id)
            || now < cap.authorized_at
            || now >= cap.expires
            || store.conn.is_autocommit()
        {
            return Err(denied());
        }
        let expected = cap.instances.get(&graph).ok_or_else(denied)?;
        if store.writer_graph_instance(&expected.graph)? != *expected {
            return Err(denied());
        }
        Ok(())
    })
}
