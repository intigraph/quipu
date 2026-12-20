//! Trusted startup enrollment on the admitted S1 owner, never a request route.
use crate::{
    Error, Result, Store,
    config::{IngestPilotConfig, ServerConfig},
    graph_catalog::Catalog,
    writer_scope::{WriteGrant, WriteOperation},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, path::PathBuf};

/// Explicit opt-in within the enabled ingest pilot. No discovery or defaults.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Owner-only enrollment packet, containing no bearer.
    pub enrollment_file: PathBuf,
    /// Owner-only commit/admission receipt, published before serving routes.
    pub receipt_file: PathBuf,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Packet {
    version: u32,
    catalog_revision: u64,
    owner_generation: u64,
    policy: String,
    grant: WriteGrant,
}
/// Committed grant identity and exact route pins. Not a bearer or a write receipt.
#[derive(Debug, Serialize)]
pub struct Receipt {
    version: u32,
    catalog_revision: u64,
    owner_generation: u64,
    policy: String,
    grant: WriteGrant,
    applied: bool,
}
fn refuse() -> Error {
    Error::PolicyDenied("pilot writer grant initialization refused".into())
}

/// Called only by the trusted initializer on its admitted owner handle. Checks
/// every route and instance before the native BEGIN IMMEDIATE grant barrier.
/// Absence reads no packet/registry and performs no grant operation. A grant
/// that passes every check but has expired returns `Ok(None)` uninstalled:
/// expiry never refuses startup.
pub fn initialize(
    store: &Store,
    catalog: &Catalog,
    pilot: &IngestPilotConfig,
    server: &ServerConfig,
) -> Result<Option<Receipt>> {
    let Some(config) = &pilot.writer_grant else {
        return Ok(None);
    };
    if !pilot.enabled
        || config.enrollment_file == config.receipt_file
        || !config.enrollment_file.is_absolute()
        || !config.receipt_file.is_absolute()
    {
        return Err(refuse());
    }
    let bytes =
        crate::config::ingest_pilot::read_protected(&config.enrollment_file, 64 * 1024, true)?;
    let packet: Packet = serde_json::from_slice(&bytes).map_err(|_| refuse())?;
    // Catalog::new rejects duplicate graph keys before storing its private
    // BTreeMap (graph_catalog.rs:186); routes() therefore cannot return two
    // owners for one graph. Catalog::from_json delegates to that constructor.
    let route = catalog
        .routes()
        .find(|r| r.graph == pilot.graph)
        .ok_or_else(refuse)?;
    let grant = &packet.grant;
    let now = crate::time::epoch_secs();
    if packet.version != 1
        || packet.catalog_revision != catalog.revision()
        || packet.owner_generation != route.generation
        || packet.policy != route.policy
        || route.policy != pilot.installed_policy
        || route.store_id != store.store_id()?
        || route.log_epoch != store.log_epoch()?
        || grant.instance.graph != route.graph
        || grant.instance != store.writer_graph_instance(&pilot.graph)?
        || grant.operations != BTreeSet::from([WriteOperation::Knot])
        || grant.revoked
        || grant.mint_scope.is_some()
        || grant.valid_from > now
    {
        return Err(refuse());
    }
    // A fourth file does not confer authority: require the actual separate
    // scoped-writer slot and exactly one entry for the grant's credential.
    // The slot may hold other scoped principals (aegis-4qv.9.2 ruling A):
    // each one's power is its own grant, so co-located verifiers widen
    // nothing. Any ambiguity about which entry is the pilot refuses.
    if server
        .auth_token
        .as_ref()
        .is_none_or(|s| s.trim().is_empty())
        || server.scoped_reads.is_some()
        || server.replica.is_some()
        || server.relay.is_some()
        || server.session_keys.required
    {
        return Err(refuse());
    }
    let registry_path = std::path::Path::new(
        server
            .scoped_writer_credentials_file
            .as_deref()
            .ok_or_else(refuse)?,
    );
    if registry_path == config.enrollment_file || registry_path == config.receipt_file {
        return Err(refuse());
    }
    // The scoped-writer registry holds verifiers, not secrets, and is shared
    // with the server's scoped-writer auth: it is delivered 0640 root:<service>,
    // so the service reads it through its group. Refuse group/other WRITE only.
    let bytes = crate::config::ingest_pilot::read_protected(registry_path, 1024 * 1024, false)?;
    let registry = crate::crew_credentials::CredentialRegistry::parse_scoped(&bytes, "quipu")
        .map_err(|_| refuse())?;
    let raw: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| refuse())?;
    let rows = raw["credentials"].as_array().ok_or_else(refuse)?;
    let by_id = rows
        .iter()
        .filter(|c| c["credential_id"].as_str() == Some(grant.credential_id.as_str()))
        .count();
    let by_principal = rows
        .iter()
        .filter(|c| c["principal"].as_str() == Some(grant.principal.as_str()))
        .count();
    let exact = rows
        .iter()
        .filter(|c| {
            c["credential_id"].as_str() == Some(grant.credential_id.as_str())
                && c["principal"].as_str() == Some(grant.principal.as_str())
        })
        .count();
    if registry.is_empty()
        || registry.predicate_grant(&grant.credential_id).is_some()
        || registry.len() != rows.len()
        || by_id != 1
        || by_principal != 1
        || exact != 1
    {
        return Err(refuse());
    }
    isolated(&[
        (registry_path, true),
        (&config.enrollment_file, true),
        (&config.receipt_file, false),
        (&pilot.root.join(format!("{}.db", route.file_id)), false),
        (&pilot.inventory, true),
        (&pilot.credentials_file, true),
    ])?;
    // Expiry is the one check that time alone makes fail, so it must never
    // keep the owner from starting (aegis-4qv): every restart after the grant
    // lapsed would otherwise crash-loop the server. Everything above still
    // refuses, because those are configuration faults. An expired grant is not
    // installed; the store already refuses writes under an expired stored grant
    // (`writer_capability` checks validity per request), so pilot writes are
    // disabled until a renewed packet is installed at a later start. That holds
    // only when the stored grant IS this packet (so it has expired too). A
    // packet that disagrees with a stored grant of the same id is a
    // configuration fault and still refuses, exactly as before: skipping it
    // would leave a still-valid stored grant writing while startup reports
    // writes refused.
    if grant.valid_until <= now {
        if store.writer_grant_matches_stored(grant)? == Some(false) {
            return Err(refuse());
        }
        crate::metrics::metrics().observe_pilot_writer_grant(grant.valid_until, false);
        eprintln!(
            "ingest pilot writer grant {} revision {} EXPIRED at {} (now {now}): not installed; \
             pilot writes are refused until a renewed enrollment packet is installed",
            grant.id, grant.revision, grant.valid_until
        );
        return Ok(None);
    }
    let route_binding = serde_json::json!({"catalog_revision":packet.catalog_revision,
        "owner_generation":packet.owner_generation,"policy":packet.policy})
    .to_string();
    let applied = store.writer_grant_initialize(grant, &route_binding)?;
    crate::metrics::metrics().observe_pilot_writer_grant(grant.valid_until, true);
    Ok(Some(Receipt {
        version: 1,
        catalog_revision: packet.catalog_revision,
        owner_generation: packet.owner_generation,
        policy: packet.policy,
        grant: packet.grant,
        applied,
    }))
}

/// Publish only after the complete dataset was admitted. Failure keeps startup
/// closed; a committed grant is safely recognized on the next identical start.
#[cfg(unix)]
pub fn publish(config: &Config, receipt: &Receipt) -> Result<()> {
    use std::{
        fs,
        io::Write,
        os::unix::fs::{MetadataExt, PermissionsExt},
    };
    let parent = config.receipt_file.parent().ok_or_else(refuse)?;
    let meta = fs::symlink_metadata(parent).map_err(|_| refuse())?;
    let euid = rustix::process::geteuid().as_raw();
    if !meta.is_dir() || meta.uid() != euid || meta.permissions().mode() & 0o022 != 0 {
        return Err(refuse());
    }
    if let Ok(meta) = fs::symlink_metadata(&config.receipt_file)
        && (!meta.is_file() || meta.uid() != euid || meta.permissions().mode() & 0o077 != 0)
    {
        return Err(refuse());
    }
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|_| refuse())?;
    file.as_file()
        .set_permissions(fs::Permissions::from_mode(0o600))
        .map_err(|_| refuse())?;
    file.write_all(&serde_json::to_vec(receipt).map_err(|_| refuse())?)
        .map_err(|_| refuse())?;
    file.as_file().sync_all().map_err(|_| refuse())?;
    file.persist(&config.receipt_file).map_err(|_| refuse())?;
    fs::File::open(parent)
        .and_then(|f| f.sync_all())
        .map_err(|_| refuse())?;
    Ok(())
}

#[cfg(unix)]
fn isolated(paths: &[(&std::path::Path, bool)]) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let mut seen = BTreeSet::new();
    for (path, required) in paths {
        match std::fs::symlink_metadata(path) {
            Ok(meta) if meta.is_file() && seen.insert((meta.dev(), meta.ino())) => (),
            Ok(_) => return Err(refuse()),
            Err(e) if !required && e.kind() == std::io::ErrorKind::NotFound => (),
            Err(_) => return Err(refuse()),
        }
    }
    Ok(())
}
#[cfg(not(unix))]
fn isolated(_: &[(&std::path::Path, bool)]) -> Result<()> {
    Err(refuse())
}

/// Unsupported hosts refuse receipt publication rather than weakening custody.
#[cfg(not(unix))]
pub fn publish(_: &Config, _: &Receipt) -> Result<()> {
    Err(refuse())
}

#[cfg(all(test, unix))]
mod tests;
