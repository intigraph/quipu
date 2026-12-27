//! Authenticated opens, member crossings and immutable catalog publication.
use super::*;
use crate::config::IngestPilotConfig;
use crate::ownership_handoff_model::WitnessHead;
use crate::ownership_handoff_model::witness::s3::S3Objects;
use crate::ownership_handoff_model::witness::{ObjectWitness, Reply, first_record::NotKept};
use crate::store::ownership_admission::{EnrolledStartup, WitnessSource};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::MetadataExt;

/// Explicit trusted configuration for one stopped, enrolled file.
pub struct CutoverFile<'a> {
    pub db: &'a Path,
    pub inventory: &'a Path,
    pub witness: &'a IngestPilotConfig,
}

struct Source {
    expected: Option<crate::graph_catalog::Route>,
    profile: String,
    witness: ObjectWitness<S3Objects>,
}

impl WitnessSource for Source {
    fn head_evidence(
        &self,
        profile: &str,
        store_id: &str,
        anchor: u64,
        _nonce: &[u8; 32],
    ) -> Reply<(WitnessHead, Vec<(String, String)>)> {
        if profile != self.profile {
            return Reply::Unknown;
        }
        let evidence = self.witness.head_evidence(store_id, anchor);
        if let Some(route) = &self.expected {
            match &evidence {
                Reply::Ok((WitnessHead::Active { authority }, _))
                    if authority.store_id == route.store_id
                        && authority.epoch == route.log_epoch
                        && authority.policy == route.policy => {}
                // S1 refuses these states explicitly. Preserve that evidence.
                Reply::Ok((WitnessHead::Reserved { .. } | WitnessHead::Retired { .. }, _)) => {}
                _ => return Reply::Unknown,
            }
        }
        evidence
    }
    fn keeps_first_record(&self) -> std::result::Result<(), NotKept> {
        self.witness.keeps_first_record()
    }
}

fn source(file: &CutoverFile<'_>) -> Result<Source> {
    let store = Store::open_read_only(path(file.db)?)?;
    witness_source(file.witness, store.store_id()?, None)
}

fn witness_source(
    config: &IngestPilotConfig,
    id: String,
    expected: Option<crate::graph_catalog::Route>,
) -> Result<Source> {
    let backend = super::super::ownership_enroll_pilot::pilot_backend(config)?;
    Ok(Source {
        expected,
        profile: config.profile.clone(),
        witness: ObjectWitness::attach(id, backend),
    })
}

pub(in crate::store) fn routed_witness(
    config: &IngestPilotConfig,
    route: &crate::graph_catalog::Route,
) -> Result<impl WitnessSource> {
    if route.policy != config.installed_policy {
        return Err(refused("witness policy differs from catalog"));
    }
    witness_source(config, route.store_id.clone(), Some(route.clone()))
}

/// Bind the server writer to the same authority checked at cutover.
pub(crate) fn open_legacy(
    file: &CutoverFile<'_>,
    catalog: &crate::graph_catalog::GraphSetCatalog,
) -> Result<Store> {
    let route = catalog
        .physical()
        .legacy_participant()
        .ok_or_else(|| refused("missing legacy participant"))?;
    if route.policy != file.witness.installed_policy {
        return Err(refused("legacy policy differs from catalog"));
    }
    let db = path(file.db)?;
    let verify = |store: &Store| -> Result<()> {
        if store.store_id()? != route.store_id || store.log_epoch()? != route.log_epoch {
            return Err(refused("legacy identity or epoch differs from catalog"));
        }
        super::super::graph_owner::GraphSetRouter::verify_fence(catalog, store)
    };
    verify(&Store::open_read_only(db)?)?;
    let witness = routed_witness(file.witness, route)?;
    let store = Store::open_enrolled(
        db,
        &EnrolledStartup {
            inventory: file.inventory,
            witness: &witness,
        },
    )?;
    store.require_ownership()?;
    verify(&store)?;
    Ok(store)
}

pub(super) fn path(p: &Path) -> Result<&str> {
    p.to_str().ok_or_else(|| refused("non-UTF8 database path"))
}

/// Narrow public coordinator: no caller can obtain an enrolled writable handle.
/// Dry run authenticates both files, then inspects through read-only handles.
pub fn cutover_pilot_set(
    legacy: &CutoverFile<'_>,
    owner: &CutoverFile<'_>,
    request: &Cutover<'_>,
) -> Result<CutoverStatus> {
    let (mut legacy, mut owner) = open_pair(legacy, owner, request.catalog, request.execute)?;
    run(&mut legacy, &mut owner, request, |_| Ok(()))
}

/// Authenticate both files against their witness and the installed policies,
/// then open them: exclusively leased for writing, or read-only.
pub(super) fn open_pair(
    legacy: &CutoverFile<'_>,
    owner: &CutoverFile<'_>,
    catalog: &[u8],
    execute: bool,
) -> Result<(Store, Store)> {
    let ls = source(legacy)?;
    let os = source(owner)?;
    let lc = EnrolledStartup {
        inventory: legacy.inventory,
        witness: &ls,
    };
    let oc = EnrolledStartup {
        inventory: owner.inventory,
        witness: &os,
    };
    let la = super::super::ownership_admission::admit(legacy.db, &lc)?;
    let oa = super::super::ownership_admission::admit(owner.db, &oc)?;
    if la.pin_parts().1.policy != legacy.witness.installed_policy
        || oa.pin_parts().1.policy != owner.witness.installed_policy
    {
        return Err(refused("installed policy differs from enrolled authority"));
    }
    let catalog = crate::graph_catalog::GraphSetCatalog::from_json(catalog)?;
    let route = catalog
        .physical()
        .routes()
        .find(|r| r.store_id == oa.pin_parts().1.store_id)
        .ok_or_else(|| refused("catalog does not name the admitted owner"))?;
    if route.policy != owner.witness.installed_policy
        || catalog
            .physical()
            .legacy_participant()
            .is_none_or(|r| r.policy != legacy.witness.installed_policy)
    {
        return Err(refused("catalog policy differs from installed policy"));
    }
    let legacy_store = if execute {
        Store::open_enrolled(path(legacy.db)?, &lc)?
    } else {
        Store::open_read_only(path(legacy.db)?)?
    };
    let owner_store = if execute {
        Store::open_enrolled(path(owner.db)?, &oc)?
    } else {
        Store::open_read_only(path(owner.db)?)?
    };
    la.same_file_as_admitted()?;
    oa.same_file_as_admitted()?;
    if execute {
        for store in [&legacy_store, &owner_store] {
            store
                .writer_lease
                .as_ref()
                .ok_or_else(|| refused("disk writer lease required"))?
                .claim_exclusive()?;
        }
    }
    Ok((legacy_store, owner_store))
}

pub(super) fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub(super) fn same_pin(store: &Store, pin: &super::super::set_prepare::FilePin) -> Result<bool> {
    let meta = std::fs::symlink_metadata(
        store
            .conn
            .path()
            .ok_or_else(|| refused("disk file required"))?,
    )
    .map_err(refused)?;
    Ok(meta.is_file() && meta.dev() == pin.device && meta.ino() == pin.inode)
}

pub(super) fn same_directory(journal: &Path, catalog: &Path) -> Result<()> {
    let parent = |p: &Path| -> Result<std::path::PathBuf> {
        p.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .canonicalize()
            .map_err(refused)
    };
    if parent(journal)? != parent(catalog)? || journal.file_name() == catalog.file_name() {
        return Err(refused(
            "coordinator journal must be a distinct file beside the catalog",
        ));
    }
    Ok(())
}

pub(super) fn publication(path: &Path, expected: &[u8]) -> Result<bool> {
    use std::io::Read;
    match super::super::ownership_latch::no_follow(OpenOptions::new().read(true)).open(path) {
        Ok(file) => {
            super::super::ownership_latch::regular(&file)?;
            let mut bytes = Vec::new();
            file.take(expected.len() as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(refused)?;
            if bytes != expected {
                return Err(refused("publication path contains another catalog"));
            }
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(refused(e)),
    }
}

pub(super) fn publish(path: &Path, bytes: &[u8]) -> Result<()> {
    let staged = super::super::ownership_latch::sibling(path, ".staged")?;
    let mut file = super::super::ownership_latch::no_follow(
        OpenOptions::new().write(true).create(true).truncate(false),
    )
    .open(&staged)
    .map_err(refused)?;
    super::super::ownership_latch::regular(&file)?;
    file.set_len(0).map_err(refused)?;
    file.write_all(bytes).map_err(refused)?;
    file.sync_all().map_err(refused)?;
    // A new immutable generation becomes visible in one directory operation.
    rustix::fs::renameat_with(
        rustix::fs::CWD,
        &staged,
        rustix::fs::CWD,
        path,
        rustix::fs::RenameFlags::NOREPLACE,
    )
    .map_err(refused)?;
    File::open(
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )
    .and_then(|d| d.sync_all())
    .map_err(refused)
}

fn boundary(store: &Store, graph: &str, generation: i64) -> Result<Option<i64>> {
    let rows = store.member_migration_boundaries()?;
    if rows
        .iter()
        .any(|b| b.graph == graph && b.member_generation > generation)
    {
        return Err(refused("member has a newer migration boundary"));
    }
    match rows
        .iter()
        .find(|b| b.graph == graph && b.member_generation == generation)
    {
        Some(b) if b.reason == "set_forward" => Ok(Some(b.restart_tx)),
        Some(_) => Err(refused("member generation belongs to another migration")),
        None => Ok(None),
    }
}

pub(super) fn verify_boundary(store: &Store, graph: &str, generation: i64, tx: i64) -> Result<()> {
    if boundary(store, graph, generation)? != Some(tx) {
        return Err(refused(
            "forwarded record lacks matching committed member boundary",
        ));
    }
    Ok(())
}

pub(super) fn source_boundary(
    store: &mut Store,
    graph: &str,
    generation: i64,
    at: &str,
) -> Result<i64> {
    if let Some(tx) = boundary(store, graph, generation)? {
        return Ok(tx);
    }
    store.ownership_transaction(|s| {
        if s.committed_graph_id(graph)?.is_none() {
            return Ok(s
                .record_empty_set_boundary(graph, generation, at)?
                .restart_tx);
        }
        Ok(
            s.with_member_migration(graph, generation, "set_forward", at, |_| Ok(()))?
                .1
                .restart_tx,
        )
    })
}

pub(super) fn forward_member(
    store: &mut Store,
    legacy: &Store,
    graph: &str,
    generation: i64,
    record: &journal::Record,
    prepared_tx: i64,
) -> Result<i64> {
    let at = &record.ts;
    let sealed = record.legacy_current_digest.as_deref().unwrap_or_default();
    // Both checks compare the owner's whole member with the admission seal
    // that the caller proved equal to the fenced legacy member.
    if let Some(tx) = boundary(store, graph, generation)? {
        if current_digest(store, graph)? != sealed {
            return Err(refused(
                "committed member crossing no longer equals the fenced cut",
            ));
        }
        return Ok(tx);
    }
    let (_, boundary) = store.ownership_transaction(|s| {
        s.with_member_migration(graph, generation, "set_forward", at, |s| {
            let (old, new) = super::catchup::later_claims(legacy, s, graph, prepared_tx)?;
            rewrite_changed(s, graph, at, &old, &new)?;
            if current_digest(s, graph)? == sealed {
                return Ok(());
            }
            // A legacy change without transaction coordinates (deleted rows):
            // compare the complete members before refusing.
            let old = s.export_routed_graph(graph)?;
            let new = legacy.export_declared_set_member(graph)?;
            rewrite_changed(s, graph, at, &old, &new)?;
            if current_digest(s, graph)? != sealed {
                return Err(refused("member catch-up equality failed"));
            }
            Ok(())
        })
    })?;
    Ok(boundary.restart_tx)
}

/// Catch up every member that has no boundary yet, prove ALL members equal to
/// their seals after the last of those writes, and commit the boundaries, in
/// one transaction. The returned evidence covers the committed state: after
/// the digests only the counted boundary rows are written.
pub(super) fn cross_set(
    store: &mut Store,
    legacy: &Store,
    generation: i64,
    sealed: &[journal::Record],
    prepared_tx: i64,
) -> Result<Proven> {
    let graphs: Vec<_> = sealed.iter().map(|r| r.member_graph_iri.as_str()).collect();
    store.ownership_transaction(|s| {
        // First transaction of each crossing made here.
        let mut starts = BTreeMap::new();
        for record in sealed {
            let graph = record.member_graph_iri.as_str();
            if boundary(s, graph, generation)?.is_none() {
                starts.insert(graph, s.latest_tx_id()? + 1);
                let (old, new) = super::catchup::later_claims(legacy, s, graph, prepared_tx)?;
                rewrite_changed(s, graph, &record.ts, &old, &new)?;
            }
        }
        let mut read = Proven::read(s, &graphs)?;
        let unequal = |read: &Proven| -> Vec<&journal::Record> {
            let equal = |r: &&journal::Record| {
                read.digests().get(&r.member_graph_iri) == r.legacy_current_digest.as_ref()
            };
            sealed.iter().filter(|r| !equal(r)).collect()
        };
        let repair = unequal(&read);
        for record in &repair {
            let graph = record.member_graph_iri.as_str();
            if !starts.contains_key(graph) {
                return Err(refused(
                    "committed member crossing no longer equals the fenced cut",
                ));
            }
            // A legacy change without transaction coordinates (deleted rows):
            // compare the complete members before refusing.
            let old = s.export_routed_graph(graph)?;
            let new = legacy.export_declared_set_member(graph)?;
            rewrite_changed(s, graph, &record.ts, &old, &new)?;
        }
        if !repair.is_empty() {
            read.current(s)?;
            if !unequal(&read).is_empty() {
                return Err(refused("member catch-up equality failed"));
            }
        }
        for record in sealed {
            let graph = record.member_graph_iri.as_str();
            if let Some(start) = starts.get(graph) {
                // The boundary row and its transaction marker.
                read.watch.allow(s, 2, |s| {
                    s.record_member_migration_boundary(
                        graph,
                        *start,
                        generation,
                        "set_forward",
                        &record.ts,
                    )
                })?;
            }
        }
        Ok(read)
    })
}

/// The restart transaction of a crossing that is already committed.
pub(super) fn crossed(store: &Store, graph: &str, generation: i64) -> Result<i64> {
    boundary(store, graph, generation)?
        .ok_or_else(|| refused("member crossing has no committed boundary"))
}

pub(super) fn require_source_boundary(store: &Store, graph: &str, generation: i64) -> Result<()> {
    if boundary(store, graph, generation)?.is_none() {
        return Err(refused(
            "forwarded record lacks a committed legacy boundary",
        ));
    }
    Ok(())
}

pub(super) fn sync_parent(path: &Path) -> Result<()> {
    File::open(
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )
    .and_then(|d| d.sync_all())
    .map_err(refused)
}

fn datum(store: &Store, f: &GraphFact, op: crate::Op) -> Result<crate::Datum> {
    Ok(crate::Datum {
        entity: store.intern(&f.fact.subject)?,
        attribute: store.intern(&f.fact.predicate)?,
        value: match &f.fact.object {
            Ok(iri) => crate::Value::Ref(store.intern(iri)?),
            Err(v) => v.clone(),
        },
        valid_from: f.fact.valid_from.clone(),
        valid_to: None,
        op,
    })
}

/// Copy only the changed claims. The caller still proves the whole member
/// equal to the fenced cut, so a wrongly skipped claim refuses the crossing.
fn rewrite_changed(
    store: &mut Store,
    graph: &str,
    at: &str,
    old: &[GraphFact],
    new: &[GraphFact],
) -> Result<()> {
    let (retract, assert) = super::catchup::changed_claims(old, new);
    if retract.is_empty() && assert.is_empty() {
        return Ok(());
    }
    let g = store
        .committed_graph_id(graph)?
        .ok_or_else(|| refused("missing prepared member"))?;
    // Close changed claims with normal retractions; keep every historical row.
    let retracts = retract
        .into_iter()
        .map(|f| datum(store, f, crate::Op::Retract))
        .collect::<Result<Vec<_>>>()?;
    if !retracts.is_empty() {
        store.transact_to_graph(&retracts, at, None, Some("set-forward"), g)?;
    }
    let mut groups: BTreeMap<Option<&str>, Vec<crate::Datum>> = BTreeMap::new();
    for f in assert {
        groups
            .entry(f.source.as_deref())
            .or_default()
            .push(datum(store, f, crate::Op::Assert)?);
    }
    for (source, datums) in groups {
        store.transact_to_graph_scoped(&datums, at, None, source, g, source)?;
    }
    Ok(())
}
