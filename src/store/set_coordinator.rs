//! Offline coordinator inspection and witnessed completion of a reverse.
use super::{
    io,
    journal::{Binding, Journal, Record, Step},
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
    let journal = Journal::existing(path, &binding, execute)?;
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
    let mut steps = Vec::new();
    for (graph, record) in progress.members {
        steps.push(record.as_ref().map(|r| r.step));
        members.push(json!({"graph":graph,"last":record}));
    }
    let has = |step| steps.contains(&Some(step));
    let next = if steps.contains(&None) || has(Step::Admitted) {
        Some("set-admit")
    } else if has(Step::Fenced) || has(Step::Forwarded) {
        Some("set-cutover")
    } else if has(Step::Reconciling) || (has(Step::Published) && has(Step::Reversed)) {
        Some("set-reverse")
    } else if has(Step::Reversed) && has(Step::Retired) {
        Some("set-retire")
    } else if has(Step::Reversed) {
        // The last reverse append precedes the atomic catalog replacement.
        return Ok(json!({
            "members": members, "next_command": null, "journal_only": true,
            "resume_if_live": {"plan": "set-reverse", "successor": "set-retire"}
        }));
    } else {
        None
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
