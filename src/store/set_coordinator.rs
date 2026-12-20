//! Offline coordinator inspection and witnessed completion of a reverse.
use super::{
    io,
    journal::{self, Binding, Journal, Record, Step},
    refused,
};
use crate::store::{PilotRetire, SetRetirement, Store, retire_pilot_set_owner, set_prepare::Phase};
use crate::{Result, config::IngestPilotConfig};
use serde_json::{Value, json};
use std::path::Path;

struct Progress {
    journal: Journal,
    members: Vec<(String, Option<Record>)>,
}

fn inspect(owner: &Path, plan: &[u8], path: &Path, execute: bool) -> Result<Progress> {
    let store = Store::open_read_only(
        owner
            .to_str()
            .ok_or_else(|| refused("invalid owner path"))?,
    )?;
    // The owner may have accepted writes since preparation. Check the sealed
    // plan and file pin, without requiring the original snapshot to be current.
    let preparation = store
        .read_prepare()?
        .ok_or_else(|| refused("missing preparation"))?;
    let seal = preparation.status();
    if seal.phase != Phase::AwaitingAdmission || seal.catalog_sha256 != io::digest(plan) {
        return Err(refused(
            "incomplete preparation or changed planning catalog",
        ));
    }
    let binding = Binding {
        version: 1,
        set_id: seal.destination.store_id.clone(),
        catalog_sha256: seal.catalog_sha256.clone(),
        preparation_sha256: io::digest(&serde_json::to_vec(seal).map_err(refused)?),
    };
    let journal = journal::open(path, &binding, execute)?;
    if journal.records.iter().any(|r| {
        r.owner_file_epoch != seal.destination.log_epoch
            || !seal.members.iter().any(|m| m.graph == r.member_graph_iri)
    }) {
        return Err(refused(
            "coordinator member or epoch differs from preparation",
        ));
    }
    let members = seal
        .members
        .iter()
        .map(|m| {
            (
                m.graph.clone(),
                journal.last(&binding.set_id, &m.graph).cloned(),
            )
        })
        .collect();
    Ok(Progress { journal, members })
}

/// Read-only progress hints. Only the phase-specific entry points may resume
/// work, after repeating their own authenticated preflight.
pub fn coordinator_status(owner: &Path, plan: &[u8], path: &Path) -> Result<Value> {
    let progress = inspect(owner, plan, path, false)?;
    let mut members = Vec::new();
    let mut earliest = 7;
    for (graph, record) in progress.members {
        let step = record.as_ref().map(|r| r.step);
        earliest = earliest.min(match step {
            None | Some(Step::Admitted) => 0,
            Some(Step::Fenced | Step::Forwarded) => 1,
            Some(Step::Published) => 2,
            Some(Step::Reconciling) => 3,
            Some(Step::Reversed) => 4,
            Some(Step::Retired) => 5,
        });
        members.push(json!({"graph":graph,"last":record}));
    }
    let next = match earliest {
        0 => Some("set-admit"),
        1 => Some("set-cutover"),
        2 if !progress
            .journal
            .records
            .iter()
            .any(|r| r.step == Step::Reconciling) =>
        {
            None
        }
        2 | 3 => Some("set-reverse"),
        4 if progress
            .journal
            .records
            .iter()
            .any(|r| r.step == Step::Retired) =>
        {
            Some("set-retire")
        }
        4 => Some("set-reverse"),
        _ => None,
    };
    Ok(json!({"members":members,"next_command":next,"journal_only":true}))
}

/// Require the published successor and a complete forward and reverse record
/// for each member. Hold the coordinator lock through witness completion.
pub fn retire_reversed_set(
    config: &IngestPilotConfig,
    request: &PilotRetire<'_>,
    evidence: SetRetirement<'_>,
    path: &Path,
    live: &Path,
) -> Result<Value> {
    io::same_directory(path, live)?;
    let mut progress = inspect(request.owner_db, evidence.current, path, request.execute)?;
    if progress.members.iter().any(|(_, r)| {
        !matches!(
            r.as_ref().map(|r| r.step),
            Some(Step::Reversed | Step::Retired)
        )
    }) {
        return Err(refused(
            "every member must be published and reversed before retirement",
        ));
    }
    if crate::store::set_reverse::catalog_bytes(live)? != evidence.next {
        return Err(refused("reverse successor is not published"));
    }
    let report = retire_pilot_set_owner(config, request, evidence)?;
    if request.execute {
        for (_, record) in progress.members {
            let last = record.ok_or_else(|| refused("missing reverse record"))?;
            if last.step != Step::Retired {
                progress.journal.append(Record {
                    step: Step::Retired,
                    ts: crate::time::now_iso(),
                    ..last
                })?;
            }
        }
    }
    Ok(report)
}
