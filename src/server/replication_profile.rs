//! Startup admission of the legacy and scoped replication registries.

use super::load_registry;

/// Install the configured replication registries. The legacy (full-store)
/// and scoped registries may coexist only when they share no principal.
pub(super) fn replication_policy(
    config: &quipu::config::ServerConfig,
    auth_policy: quipu::http_auth::BearerPolicy,
) -> Result<quipu::http_auth::BearerPolicy, String> {
    let legacy_path = config.replication_credentials_file.as_deref();
    let profile = config.scoped_replication.as_ref();
    if legacy_path.is_none() && profile.is_none() {
        return Ok(auth_policy);
    }
    let eligible = auth_policy.requires_auth()
        && config.scoped_reads.is_none()
        && config.replica.is_none()
        && config.relay.is_none()
        && !config.session_keys.required
        && !config.read_only;
    let load = |path: &str| match load_registry(path) {
        Ok(registry) if eligible && !registry.is_empty() => Ok(registry),
        _ => Err("replication credential authority unavailable".to_string()),
    };
    let legacy = legacy_path.map(load).transpose()?;
    let scoped = match profile {
        None => None,
        Some(scope) => {
            scope
                .policy
                .open_policy()
                .map_err(|_| "replication policy unavailable".to_string())?;
            Some((scope, load(&scope.credentials_file)?))
        }
    };
    // Both registries may coexist only when disjoint: each principal keeps
    // exactly one replication semantics, legacy (unscoped) or scoped.
    if let (Some(legacy), Some((scope, scoped)), Some(legacy_path)) =
        (&legacy, &scoped, legacy_path)
        && let Some(principal) = legacy.shared_principal(scoped)
    {
        return Err(format!(
            "replication principal {principal} is listed in both \
             replication_credentials_file ({legacy_path}) and \
             [quipu.server.scoped_replication] credentials_file ({})",
            scope.credentials_file
        ));
    }
    let mut policy = auth_policy;
    if let Some(registry) = legacy {
        policy = policy.with_replication_only(registry)?;
    }
    if let Some((scope, registry)) = scoped {
        policy = policy.with_scoped_replication(scope.clone(), registry)?;
        if std::env::var("QUIPU_SCOPED_REPLICATION_ALLOW_SHAPES").as_deref() == Ok("true") {
            policy = policy.with_scoped_shapes();
        }
    }
    Ok(policy)
}

#[cfg(test)]
#[path = "replication_profile_tests.rs"]
mod tests;
