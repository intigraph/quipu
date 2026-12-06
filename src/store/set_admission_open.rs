//! The single crate-public offline entry point. Enrolled startup stays private.
use super::*;
use crate::config::IngestPilotConfig;
use crate::ownership_handoff_model::{
    WitnessHead,
    witness::{ObjectWitness, Reply, s3::S3Objects},
};
use crate::store::ownership_admission::{EnrolledStartup, WitnessSource};

/// Explicit offline operator packet. The caller stops both writers first;
/// exclusive native leases also refuse a cooperating writer still in use.
pub struct Admit<'a> {
    pub legacy: &'a Path,
    pub owner: &'a Path,
    pub catalog: &'a Path,
    pub journal: &'a Path,
    pub graph: &'a str,
    pub members: &'a [String],
    pub legacy_witness: &'a IngestPilotConfig,
    pub owner_witness: &'a IngestPilotConfig,
    pub execute: bool,
}

struct Source {
    profile: String,
    witness: ObjectWitness<S3Objects>,
}
impl WitnessSource for Source {
    fn head_evidence(
        &self,
        profile: &str,
        id: &str,
        anchor: u64,
        _: &[u8; 32],
    ) -> Reply<(WitnessHead, Vec<(String, String)>)> {
        if profile != self.profile {
            return Reply::Unknown;
        }
        self.witness.head_evidence(id, anchor)
    }
}

fn authenticated(path: &Path, id: &str, config: &IngestPilotConfig) -> Result<Store> {
    let backend = super::super::ownership_enroll_pilot::pilot_backend(config)?;
    let source = Source {
        profile: config.profile.clone(),
        witness: ObjectWitness::attach(id.to_owned(), backend),
    };
    let startup = EnrolledStartup {
        inventory: &config.inventory,
        witness: &source,
    };
    let store = Store::open_enrolled(
        path.to_str()
            .ok_or_else(|| refused(Refusal::Identity, "non-UTF8 database path"))?,
        &startup,
    )
    .map_err(|e| refused(Refusal::Authentication, e))?;
    store
        .writer_lease
        .as_ref()
        .ok_or_else(|| refused(Refusal::Busy, "disk writer lease required"))?
        .claim_exclusive()
        .map_err(|e| refused(Refusal::Busy, e))?;
    Ok(store)
}

/// Authenticate through S1, prove exact prepared membership, then persist
/// admission and fences. Dry run authenticates but writes no coordinator
/// record or fence. It may refresh the ordinary S1 startup audit receipt.
pub fn admit(request: &Admit<'_>) -> Result<serde_json::Value> {
    let bytes = crate::config::ingest_pilot::read_protected(request.catalog, 1024 * 1024, false)?;
    let catalog = GraphSetCatalog::from_json(&bytes)?;
    let members = membership(&catalog, request.graph, request.members)?;
    if request.catalog.parent().and_then(|p| p.canonicalize().ok())
        != request.journal.parent().and_then(|p| p.canonicalize().ok())
        || request.catalog == request.journal
    {
        return Err(refused(
            Refusal::Journal,
            "journal must be a separate file beside the catalog",
        ));
    }
    let legacy_pin = catalog
        .physical()
        .legacy_participant()
        .ok_or_else(|| refused(Refusal::Identity, "explicit legacy pin required"))?;
    let route = catalog
        .physical()
        .routes()
        .find(|r| Some(r.graph.as_str()) == catalog.owner_key(request.graph))
        .unwrap();
    if request.owner_witness.installed_policy != route.policy
        || request.legacy_witness.installed_policy != legacy_pin.policy
    {
        return Err(refused(
            Refusal::Identity,
            "witness policy differs from catalog",
        ));
    }
    // Only these admitted handles reach the coordinator. No ordinary-open
    // fallback exists, even for an unmarked or forged source file.
    let legacy = authenticated(request.legacy, &legacy_pin.store_id, request.legacy_witness)?;
    let owner = authenticated(request.owner, &route.store_id, request.owner_witness)?;
    let records = run(
        &legacy,
        &owner,
        &bytes,
        request.graph,
        &members,
        request.journal,
        request.execute,
        || Ok(()),
    )?;
    Ok(
        serde_json::json!({"members":members,"records":records,"legacy_authoritative":true,
        "next_barrier":"member catch-up and whole-set catalog publication"}),
    )
}
