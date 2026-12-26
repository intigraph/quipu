//! Request and session authority for graph-scoped replication.
use axum::{
    extract::Request,
    http::StatusCode,
    middleware::Next,
    response::{IntoResponse, Response},
};
use quipu::{
    crew_credentials::{CredentialRegistry, CrewPrincipal},
    read_authorization::{
        OwnerReadPolicy, ReadIdentity, ReadOperation, profile::ScopedReplicationConfig,
    },
};
use std::{collections::BTreeSet, sync::Arc};

use quipu::http_auth::BearerPolicy;

struct Caller {
    shapes: bool,
    profile: ScopedReplicationConfig,
    registry: CredentialRegistry,
    principal: CrewPrincipal,
    identity: ReadIdentity,
}

tokio::task_local! {
    static CALLER: Arc<Caller>;
}

pub(super) async fn run(
    policy: &BearerPolicy,
    header: Option<&str>,
    principal: CrewPrincipal,
    req: Request,
    next: Next,
) -> Response {
    let Some((profile, registry)) = policy.scoped_replication() else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let Ok(identity) = ReadIdentity::authenticate_named(registry, header) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let caller = Arc::new(Caller {
        shapes: policy.allows_scoped_shapes(),
        profile: profile.clone(),
        registry: registry.clone(),
        principal: principal.clone(),
        identity,
    });
    CALLER
        .scope(
            caller,
            crate::auth::run_named_class(req, next, principal, "scoped_replication"),
        )
        .await
}

struct Binding {
    caller: Arc<Caller>,
    graphs: BTreeSet<String>,
    named: BTreeSet<String>,
}

impl Binding {
    fn allowed(&self) -> bool {
        self.authorized_names()
            .is_some_and(|names| names == self.named)
    }

    fn authorized_names(&self) -> Option<BTreeSet<String>> {
        let c = &self.caller;
        let registry = crate::auth::load_registry(&c.profile.credentials_file).ok()?;
        if registry != c.registry {
            return None;
        }
        let authority = &c.profile.policy;
        let policy =
            OwnerReadPolicy::existing_snapshot(&authority.policy_path, &authority.owner).ok()?;
        let now = quipu::time::epoch_secs();
        if now == 0 {
            return None;
        }
        let read = policy
            .authorize(
                &c.identity,
                ReadOperation::Replicate,
                Some(&self.graphs),
                now,
            )
            .ok()?;
        Some(read.store_wide_shapes().clone())
    }
}

/// The request's graph-scoped caller, if any, captured so that work outliving
/// the request scope (a WebSocket's subscriptions) admits against it later.
#[derive(Clone)]
pub(crate) struct Scope(Option<Arc<Caller>>);

impl Scope {
    /// The caller of the request being served; unscoped outside one.
    pub(crate) fn current() -> Self {
        Self(CALLER.try_with(Arc::clone).ok())
    }

    /// Whether the caller holds graph-scoped authority, not central authority.
    pub(crate) fn is_scoped(&self) -> bool {
        self.0.is_some()
    }

    /// [`Access::admit`] for this caller.
    pub(crate) async fn admit(&self, graphs: &[String], context: &[String]) -> Option<Access> {
        let Some(caller) = self.0.clone() else {
            return Some(Access(None));
        };
        let (scope, context) = quipu::asof_share::scope_lists(graphs, context).ok()?;
        let mut binding = Binding {
            caller,
            graphs: scope.into_iter().chain(context).collect(),
            named: BTreeSet::new(),
        };
        crate::base::blocking(move || {
            let Some(names) = binding.authorized_names() else {
                return Ok(None);
            };
            binding.named = names;
            Ok(Some(Access(Some(Arc::new(binding)))))
        })
        .await
        .ok()
        .flatten()
    }

    /// A scoped caller authenticated by `header` against `profile`, as the
    /// replication middleware binds one.
    #[cfg(test)]
    pub(crate) fn for_caller(profile: &ScopedReplicationConfig, header: &str) -> Self {
        let registry = crate::auth::load_registry(&profile.credentials_file).unwrap();
        let principal = registry.authenticate(Some(header)).unwrap();
        let identity = ReadIdentity::authenticate_named(&registry, Some(header)).unwrap();
        Self(Some(Arc::new(Caller {
            shapes: false,
            profile: profile.clone(),
            registry,
            principal,
            identity,
        })))
    }
}

/// Unscoped sessions retain the legacy transport rules. A scoped caller
/// cannot challenge them, even with a valid session identifier.
#[derive(Clone)]
pub(crate) struct Access(Option<Arc<Binding>>);

impl Access {
    pub(crate) async fn admit(graphs: &[String], context: &[String]) -> Option<Self> {
        Scope::current().admit(graphs, context).await
    }

    pub(crate) async fn challenge(&self) -> bool {
        match (&self.0, CALLER.try_with(Arc::clone)) {
            (None, Err(_)) => true,
            (Some(binding), Ok(caller))
                if caller.principal == binding.caller.principal
                    && caller.registry == binding.caller.registry
                    && caller.shapes == binding.caller.shapes
                    && caller.profile == binding.caller.profile =>
            {
                self.allowed().await
            }
            _ => false,
        }
    }

    pub(crate) fn include_shapes(&self, session: &mut quipu::replicate_source::Session) {
        match &self.0 {
            None => session.include_shapes(),
            Some(b) => {
                session.include_scoped_shapes(&b.caller.profile.shape_scopes, &b.graphs, &b.named);
            }
        }
    }

    pub(crate) fn allows_shapes(&self) -> bool {
        self.0.as_ref().is_none_or(|b| b.caller.shapes)
    }

    pub(crate) fn check(&self) -> bool {
        self.0.as_ref().is_none_or(|binding| binding.allowed())
    }

    pub(crate) async fn allowed(&self) -> bool {
        let Some(binding) = self.0.clone() else {
            return true;
        };
        crate::base::blocking(move || Ok(binding.allowed()))
            .await
            .unwrap_or(false)
    }
}
