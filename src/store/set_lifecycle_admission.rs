//! Offline admission only. No catalog publication, ROOT edits or retirement.
use crate::store::{Store, ownership_admission::EnrolledStartup, set_prepare::Status};
use crate::{Error, Result, config::IngestPilotConfig, graph_catalog::GraphSetCatalog};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path};

use super::{
    journal::{Binding, Journal, Record, Step},
    refused,
};

/// Machine-readable refusals requiring operator correction, never a merge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdmissionRefusal {
    MembershipMismatch,
    FenceBreach,
}

/// Explicit paths and complete membership; none are discovered from an IRI.
pub struct Admit<'a> {
    pub legacy: &'a Path,
    pub owner: &'a Path,
    pub legacy_inventory: &'a Path,
    pub owner_inventory: &'a Path,
    pub catalog: &'a Path,
    /// Append-only coordinator journal, beside the planning catalog.
    pub journal: &'a Path,
    pub graph: &'a str,
    pub members: &'a [String],
    pub execute: bool,
}

/// Plan read-only, or authenticate both enrolled files and fence the complete
/// set. Execution takes nonblocking exclusive writer leases on both files.
/// Neither branch enrolls a file or publishes the planning catalog.
pub fn admit(
    legacy_config: &IngestPilotConfig,
    owner_config: &IngestPilotConfig,
    request: &Admit<'_>,
) -> Result<serde_json::Value> {
    let bytes = protected_catalog(request.catalog)?;
    let catalog = GraphSetCatalog::from_json(&bytes)?;
    check_members(&catalog, request)?;
    check_journal_path(request)?;
    // Refuse forged/incomplete declarations before credentials, startup
    // receipts, journal creation, schema initialization or fence writes.
    if !request.execute {
        let legacy = Store::open_read_only(path(request.legacy)?)?;
        let owner = Store::open_read_only(path(request.owner)?)?;
        let (binding, prepared) = preflight(&legacy, &owner, &catalog, &bytes, request)?;
        // Cheap and before the per-member digests: a fence installed before a
        // later migration lacks that table's triggers; execute installs them.
        let missing = legacy.routed_fence_triggers_missing()?;
        check_prepared_members(&legacy, &owner, &catalog, &prepared, request)?;
        return Ok(json!({"mode":"dry-run", "binding":binding,
            "members":request.members, "authenticated":false,
            "fence_triggers_to_install":missing}));
    }
    let legacy_id = catalog.physical().legacy_store_id();
    let route = catalog.plan_read(&[request.graph])?[0].owner;
    if legacy_config.installed_policy
        != catalog
            .physical()
            .legacy_participant()
            .ok_or_else(|| refused("legacy participant required"))?
            .policy
        || owner_config.installed_policy != route.policy
    {
        return Err(refused("installed policy differs from catalog"));
    }
    let legacy_backend = crate::store::ownership_enroll_pilot::pilot_backend(legacy_config)?;
    let owner_backend = crate::store::ownership_enroll_pilot::pilot_backend(owner_config)?;
    use crate::ownership_handoff_model::witness::ObjectWitness;
    use crate::store::ownership_enroll::VerifySource;
    let legacy_source = VerifySource {
        profile: &legacy_config.profile,
        witness: ObjectWitness::attach(legacy_id.to_owned(), &legacy_backend),
    };
    let owner_source = VerifySource {
        profile: &owner_config.profile,
        witness: ObjectWitness::attach(route.store_id.clone(), &owner_backend),
    };
    run(
        request,
        &bytes,
        &EnrolledStartup {
            inventory: request.legacy_inventory,
            witness: &legacy_source,
        },
        &EnrolledStartup {
            inventory: request.owner_inventory,
            witness: &owner_source,
        },
        None,
    )
}

fn path(p: &Path) -> Result<&str> {
    p.to_str().ok_or_else(|| refused("UTF-8 path required"))
}

fn check_journal_path(r: &Admit<'_>) -> Result<()> {
    let parent = |p: &Path| {
        p.parent()
            .ok_or_else(|| refused("parent required"))?
            .canonicalize()
            .map_err(refused)
    };
    if parent(r.journal)? != parent(r.catalog)?
        || r.journal.file_name().is_none()
        || r.journal == r.catalog
        || r.journal == r.owner
        || r.journal == r.legacy
        || r.journal == r.legacy_inventory
        || r.journal == r.owner_inventory
    {
        return Err(refused("distinct journal beside the catalog required"));
    }
    let normalized = |p: &Path| -> Result<std::path::PathBuf> {
        Ok(parent(p)?.join(p.file_name().ok_or_else(|| refused("file name required"))?))
    };
    let journal = normalized(r.journal)?;
    for protected in [
        r.catalog,
        r.legacy,
        r.owner,
        r.legacy_inventory,
        r.owner_inventory,
    ] {
        let database = [r.legacy, r.owner].contains(&protected);
        let protected = normalized(protected)?;
        if journal == protected {
            return Err(refused("journal aliases a protected input"));
        }
        if database {
            let mut prefix = protected.as_os_str().to_owned();
            prefix.push(".");
            let mut sqlite_prefix = protected.as_os_str().to_owned();
            sqlite_prefix.push("-");
            if journal
                .as_os_str()
                .as_encoded_bytes()
                .starts_with(prefix.as_encoded_bytes())
                || journal
                    .as_os_str()
                    .as_encoded_bytes()
                    .starts_with(sqlite_prefix.as_encoded_bytes())
            {
                return Err(refused("journal must not alias a database sidecar"));
            }
        }
    }
    Ok(())
}

fn check_members(c: &GraphSetCatalog, r: &Admit<'_>) -> Result<()> {
    if c.member_is_routed(r.graph) != Some(true) {
        return Err(Error::GraphSetAdmission {
            reason: AdmissionRefusal::MembershipMismatch,
        });
    }
    let mut declared: Vec<_> = r.members.iter().map(String::as_str).collect();
    declared.sort();
    if declared != c.owner_graphs(r.graph)? {
        return Err(Error::GraphSetAdmission {
            reason: AdmissionRefusal::MembershipMismatch,
        });
    }
    Ok(())
}

fn protected_catalog(p: &Path) -> Result<Vec<u8>> {
    use std::{
        io::Read,
        os::unix::fs::{OpenOptionsExt, PermissionsExt},
    };
    let f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(p)
        .map_err(refused)?;
    let m = f.metadata().map_err(refused)?;
    if !m.is_file() || m.permissions().mode() & 0o022 != 0 || m.len() > 1024 * 1024 {
        return Err(refused("protected bounded regular catalog required"));
    }
    let mut bytes = Vec::new();
    f.take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(refused)?;
    if bytes.len() > 1024 * 1024 {
        return Err(refused("catalog too large"));
    }
    Ok(bytes)
}

fn preflight(
    legacy: &Store,
    owner: &Store,
    c: &GraphSetCatalog,
    bytes: &[u8],
    r: &Admit<'_>,
) -> Result<(Binding, Status)> {
    use std::os::unix::fs::MetadataExt;
    // Decodes and re-proves the whole sealed copy, so do it once per run.
    let plan = owner
        .read_prepare()?
        .ok_or_else(|| refused("sealed preparation required"))?;
    let status = plan.status();
    let source = &status.source;
    let meta = std::fs::symlink_metadata(r.legacy).map_err(refused)?;
    let route = c.plan_read(&[r.graph])?[0].owner;
    if status.phase != crate::store::set_prepare::Phase::AwaitingAdmission
        || status.catalog_sha256 != hex::encode(Sha256::digest(bytes))
        || status
            .members
            .iter()
            .map(|m| m.graph.as_str())
            .collect::<Vec<_>>()
            != c.owner_graphs(r.graph)?
        || !meta.is_file()
        || (source.device, source.inode) != (meta.dev(), meta.ino())
        || source.store_id != legacy.store_id()?
        || source.log_epoch != legacy.log_epoch()?
        || source.store_id != c.physical().legacy_store_id()
        || owner.store_id()? != route.store_id
        || owner.log_epoch()? != route.log_epoch
    {
        return Err(refused(
            "preparation, catalog or live file identity changed",
        ));
    }
    legacy.routed_fence_inventory()?;
    let binding = Binding {
        version: 1,
        set_id: route.store_id.clone(),
        catalog_sha256: hex::encode(Sha256::digest(bytes)),
        preparation_sha256: hex::encode(Sha256::digest(
            serde_json::to_vec(status).map_err(refused)?,
        )),
    };
    Ok((binding, status.clone()))
}

/// The slow half of preflight: one export and digest per member. Runs after
/// every cheap identity and fence check, so those refuse in seconds. Returns
/// each legacy member's current digest, which becomes its fence seal.
fn check_prepared_members(
    legacy: &Store,
    owner: &Store,
    c: &GraphSetCatalog,
    status: &Status,
    r: &Admit<'_>,
) -> Result<BTreeMap<String, String>> {
    let mut digests = BTreeMap::new();
    let route = c.plan_read(&[r.graph])?[0].owner;
    for member in c.owner_graphs(r.graph)? {
        let current = super::super::set_cutover::current_digest(legacy, member)?;
        digests.insert(member.to_owned(), current);
        let facts = owner.export_routed_graph(member)?;
        let sealed = status.members.iter().find(|m| m.graph == member).unwrap();
        if crate::store::graph_multiset_sha256(member, &facts) != sealed.multiset_sha256 {
            return Err(refused(
                "prepared owner current state changed before admission",
            ));
        }
    }
    for (g, rev, generation) in legacy.routed_graph_fence_rows()? {
        if c.owner_graphs(r.graph)?.contains(&g.as_str())
            && (rev, generation) != (c.physical().revision(), route.generation)
        {
            return Err(refused(
                "member already fenced at another revision/generation",
            ));
        }
    }
    Ok(digests)
}

/// SQLite's change counter for commits by any OTHER connection to this file.
fn foreign_commits(store: &Store) -> Result<i64> {
    Ok(store
        .conn
        .query_row("PRAGMA data_version", [], |r| r.get(0))?)
}

/// The digest taken before the fence is the fenced state only if nothing else
/// committed since `before`: the writer lease stops cooperating writers, this
/// catches the rest, and this handle itself writes only the fence. A refused
/// run leaves the fence and no record, so a repeat digests the member again.
fn sealed_digest(legacy: &Store, before: i64, digest: Option<&String>) -> Result<String> {
    if foreign_commits(legacy)? != before {
        return Err(Error::GraphSetAdmission {
            reason: AdmissionRefusal::FenceBreach,
        });
    }
    digest
        .cloned()
        .ok_or_else(|| refused("member digest missing"))
}

fn exclusive(store: &mut Store) -> Result<()> {
    store
        .writer_lease
        .as_ref()
        .ok_or_else(|| refused("disk writer lease required"))?
        .claim_exclusive()?;
    // Keep ordinary snapshot readers (including the native commit fence's
    // own independent reader) usable. The process-lifetime writer lease is
    // exclusive; each member fence itself is one guarded SQLite transaction.
    store.conn.busy_timeout(std::time::Duration::ZERO)?;
    Ok(())
}

fn run(
    r: &Admit<'_>,
    bytes: &[u8],
    legacy_start: &EnrolledStartup<'_>,
    owner_start: &EnrolledStartup<'_>,
    crash_after: Option<usize>,
) -> Result<serde_json::Value> {
    let c = GraphSetCatalog::from_json(bytes)?;
    check_members(&c, r)?;
    check_journal_path(r)?;
    let mut legacy = Store::open_enrolled(path(r.legacy)?, legacy_start)?;
    exclusive(&mut legacy)?;
    let mut owner = Store::open_enrolled(path(r.owner)?, owner_start)?;
    exclusive(&mut owner)?;
    let (binding, prepared) = preflight(&legacy, &owner, &c, bytes, r)?;
    // The admission owns this file's fence: complete an existing fence over
    // tables added since it was installed, then prove it, before the digests.
    let installed = legacy.ownership_operation(|s| s.reinstall_routed_fence_triggers())?;
    legacy.verify_routed_fence()?;
    let before = foreign_commits(&legacy)?;
    let digests = check_prepared_members(&legacy, &owner, &c, &prepared, r)?;
    let members = c.owner_graphs(r.graph)?;
    let route = c.plan_read(&[r.graph])?[0].owner;
    let epoch = owner.log_epoch()?;
    let mut j = Journal::open(r.journal, &binding)?;
    let mut last = BTreeMap::new();
    for rec in &j.records {
        if rec.set_id != binding.set_id
            || rec.owner_file_epoch != epoch
            || !members.contains(&rec.member_graph_iri.as_str())
            || !matches!(
                (last.get(rec.member_graph_iri.as_str()), rec.step),
                (None, Step::Admitted) | (Some(Step::Admitted), Step::Fenced)
            )
            || (rec.step == Step::Fenced) != rec.legacy_current_digest.is_some()
        {
            return Err(refused("invalid admission journal transition or binding"));
        }
        last.insert(rec.member_graph_iri.as_str(), rec.step);
    }
    for rec in &j.records {
        if rec.step == Step::Fenced
            && (rec.legacy_current_digest.as_ref() != digests.get(&rec.member_graph_iri)
                || !legacy.routed_graph_fence_rows()?.contains(&(
                    rec.member_graph_iri.clone(),
                    c.physical().revision(),
                    route.generation,
                )))
        {
            return Err(Error::GraphSetAdmission {
                reason: AdmissionRefusal::FenceBreach,
            });
        }
    }
    let mut appended = 0;
    for graph in members {
        for step in [Step::Admitted, Step::Fenced] {
            let previous = j
                .records
                .iter()
                .rev()
                .find(|r| r.member_graph_iri == graph)
                .map(|r| r.step);
            if previous == Some(Step::Fenced) || (step == Step::Admitted && previous.is_some()) {
                continue;
            }
            let seal = if step == Step::Fenced {
                legacy.ownership_operation(|s| {
                    s.fence_routed_graph(graph, c.physical().revision(), route.generation)
                })?;
                if crash_after == Some(7 + appended / 2) {
                    return Err(refused("injected crash after fence before record"));
                }
                legacy.verify_routed_fence()?;
                Some(sealed_digest(&legacy, before, digests.get(graph))?)
            } else {
                None
            };
            j.append(Record {
                set_id: binding.set_id.clone(),
                member_graph_iri: graph.into(),
                step,
                legacy_current_digest: seal,
                owner_file_epoch: epoch.clone(),
                tx_id: legacy.latest_tx_id()?,
                ts: crate::time::now_iso(),
            })?;
            appended += 1;
            if crash_after == Some(appended) {
                return Err(refused("injected crash after record"));
            }
        }
    }
    Ok(
        json!({"mode":"execute","authenticated":true,"binding":binding,"records":j.records,
        "catalog_published":false,"fence_triggers_installed":installed}),
    )
}

#[cfg(test)]
#[path = "set_lifecycle_tests.rs"]
mod tests;
