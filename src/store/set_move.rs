//! The stop of a graph-set move as one operation: admission, fences, catch-up
//! and publication in one process that keeps both exclusive writer leases.
//!
//! `set-admit` followed by `set-cutover` reads the legacy members twice, only
//! because the second command cannot know what happened between the two
//! processes. It also reads the owner members twice after the catch-up. Here
//! each file is read in full once for each state it is in, the two files at
//! the same time, and [`Proven`] shows that nothing changed since.
//!
//! The checks, the durable steps and the journal records are the ones of the
//! two commands, so either of them can finish an interrupted run, and this
//! operation can finish theirs.
use super::super::set_lifecycle::{
    admission::{self, Admit},
    proof::{Proven, Watch},
};
use super::super::set_prepare::Status;
use super::journal::{Binding, Journal, Step};
use super::{Cutover, CutoverFile, CutoverStatus, Evidence, cutover_pilot_set, io, refused};
use crate::graph_catalog::GraphSetCatalog;
use crate::{Result, store::Store};
use serde::Serialize;
use serde_json::json;
use std::{collections::BTreeMap, path::Path, time::Instant};

/// Explicit paths and complete membership, as for the two separate commands.
pub struct Move<'a> {
    /// Unpublished planning catalog, sealed by the preparation.
    pub catalog: &'a Path,
    /// Append-only coordinator journal, beside the planning catalog.
    pub journal: &'a Path,
    /// New catalog generation to publish, beside the journal.
    pub publish_catalog: &'a Path,
    pub graph: &'a str,
    pub members: &'a [String],
    pub execute: bool,
}

/// What the stop did, and how often it had to read each file in full.
#[derive(Clone, Debug, Serialize)]
pub struct Moved {
    pub cutover: CutoverStatus,
    pub fence_triggers_installed: Vec<String>,
    /// Full reads of all legacy members. More than one means that the file
    /// changed after the first read and was proven again.
    pub legacy_full_reads: usize,
    /// Full reads of all owner members after the catch-up.
    pub owner_full_reads: usize,
    /// Seconds from the start of the first read to each milestone.
    pub seconds: BTreeMap<String, f64>,
}

/// Plan read-only, or move the complete set inside one stop.
pub fn move_pilot_set(
    legacy: &CutoverFile<'_>,
    owner: &CutoverFile<'_>,
    request: &Move<'_>,
) -> Result<serde_json::Value> {
    let admit = Admit {
        legacy: legacy.db,
        owner: owner.db,
        legacy_inventory: legacy.inventory,
        owner_inventory: owner.inventory,
        catalog: request.catalog,
        journal: request.journal,
        graph: request.graph,
        members: request.members,
        execute: request.execute,
    };
    let bytes = admission::protected_catalog(request.catalog)?;
    let catalog = GraphSetCatalog::from_json(&bytes)?;
    // Refuse a wrong packet before credentials, startup receipts or writes.
    admission::check_members(&catalog, &admit)?;
    admission::check_journal_path(&admit)?;
    io::same_directory(request.journal, request.publish_catalog)?;
    let cutover = Cutover {
        catalog: &bytes,
        journal: request.journal,
        publish_catalog: request.publish_catalog,
        execute: request.execute,
    };
    let published = io::publication(request.publish_catalog, &bytes)?;
    if !request.execute {
        // Admission plans against the untouched preparation. After the last
        // fence the cutover inspection is the one that knows the state.
        let owner_store = Store::open_read_only(io::path(owner.db)?)?;
        let (_, binding) = admission::preparation(&owner_store)?;
        drop(owner_store);
        let graphs = catalog.owner_graphs(request.graph)?;
        if fences_recorded(request.journal, &binding, &graphs)? {
            let status = cutover_pilot_set(legacy, owner, &cutover)?;
            return Ok(json!({"mode":"dry-run","resumes":"set-cutover","cutover":status}));
        }
        let plan = admission::admit(legacy.witness, owner.witness, &admit)?;
        return Ok(
            json!({"mode":"dry-run","resumes":"set-admit","admission":plan,
            "catalog_published":published}),
        );
    }
    let (mut legacy_store, mut owner_store) = io::open_pair(legacy, owner, &bytes, true)?;
    admission::exclusive(&mut legacy_store)?;
    admission::exclusive(&mut owner_store)?;
    for store in [&legacy_store, &owner_store] {
        read_ahead(store)?;
    }
    let moved = run(
        &mut legacy_store,
        &mut owner_store,
        &admit,
        &cutover,
        |_| Ok(()),
    )?;
    Ok(json!({"mode":"execute","authenticated":true,"move":moved}))
}

/// A member scan follows an index, so on a busy disk it waits for one page at
/// a time. A mapped file lets the kernel read the surroundings of each miss.
/// `SQLite` maps at most the first two gigabytes; the rest is read as before.
fn read_ahead(store: &Store) -> Result<()> {
    store.conn.pragma_update(None, "mmap_size", i64::MAX)?;
    store.conn.pragma_update(None, "cache_size", -262_144)?;
    Ok(())
}

/// Every member already has its `Fenced` record, so admission is complete.
fn fences_recorded(path: &Path, binding: &Binding, graphs: &[&str]) -> Result<bool> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        // A crash can leave the new file without its first line.
        Ok(meta) if meta.is_file() && meta.len() == 0 => return Ok(false),
        _ => {}
    }
    let journal = Journal::existing(path, binding, false)?;
    Ok(graphs.iter().all(|graph| {
        journal
            .last(&binding.set_id, graph)
            .is_some_and(|r| r.step != Step::Admitted)
    }))
}

/// The owner file's half of the first phase.
struct Prepared {
    watch: Watch,
    status: Status,
    binding: Binding,
    admitted: bool,
}

/// Both files are open, authenticated and exclusively leased.
pub(super) fn run(
    legacy: &mut Store,
    owner: &mut Store,
    admit: &Admit<'_>,
    cutover: &Cutover<'_>,
    mut edge: impl FnMut(&str) -> Result<()>,
) -> Result<Moved> {
    let start = Instant::now();
    let mut seconds = BTreeMap::new();
    let mut edge = |name: &str| {
        seconds.insert(name.to_owned(), start.elapsed().as_secs_f64());
        edge(name)
    };
    let catalog = GraphSetCatalog::from_json(cutover.catalog)?;
    let graphs = catalog.owner_graphs(admit.graph)?;
    // These need no member read, so a wrong pair still refuses at once.
    admission::check_pair(legacy, owner, &catalog, admit)?;

    // Phase 1: one thread for each file. Neither read depends on the other,
    // and nothing is written before both are complete and accepted.
    let interrupt = legacy.conn.get_interrupt_handle();
    let (read, prepared) = std::thread::scope(|scope| {
        let (source, members) = (&mut *legacy, &graphs);
        let reader = scope.spawn(move || Proven::read(source, members));
        let prepared = prepared(owner, admit, &graphs);
        if prepared.is_err() {
            // The refusal is already certain: do not finish the long read.
            interrupt.interrupt();
        }
        (reader.join(), prepared)
    });
    let prepared = prepared?;
    let mut read = read.map_err(|_| refused("legacy reader stopped"))??;
    admission::check_preparation(legacy, &catalog, cutover.catalog, admit, &prepared.status)?;
    admission::check_fence_rows(legacy, &catalog, admit)?;
    edge("files-read")?;

    // Phase 2: complete the legacy fence and seal every member.
    let installed = if prepared.admitted {
        Vec::new()
    } else {
        let installed = read.watch.allow(legacy, 0, |s| {
            s.ownership_operation(|s| s.reinstall_routed_fence_triggers())
        })?;
        legacy.verify_routed_fence()?;
        let epoch = owner.log_epoch()?;
        admission::seal_members(
            legacy,
            &catalog,
            admit,
            &prepared.binding,
            &epoch,
            &mut read,
            &mut edge,
        )?;
        installed
    };

    // Phase 3: the cutover, with the evidence of phase 1.
    let mut evidence = Evidence {
        plan: prepared.watch,
        seal: prepared.status,
        legacy: read,
        owner: None,
    };
    let status = super::run_with(legacy, owner, cutover, Some(&mut evidence), &mut edge)?;
    edge("complete")?;
    Ok(Moved {
        cutover: status,
        fence_triggers_installed: installed,
        legacy_full_reads: evidence.legacy.reads,
        owner_full_reads: evidence.owner.map_or(0, |o| o.reads),
        seconds,
    })
}

/// Decode and re-prove the sealed plan once. On a first run the owner must
/// still equal it; after the last fence the crossing proves the owner instead.
fn prepared(owner: &mut Store, admit: &Admit<'_>, graphs: &[&str]) -> Result<Prepared> {
    let watch = Watch::start(owner)?;
    let (status, binding) = admission::preparation(owner)?;
    let admitted = fences_recorded(admit.journal, &binding, graphs)?;
    if !admitted {
        for graph in graphs {
            admission::check_prepared_owner(owner, &status, graph)?;
        }
    }
    Ok(Prepared {
        watch,
        status,
        binding,
        admitted,
    })
}
