//! Offline graph-set handoff. The destination keeps its physical enrollment.
//! A second pin covers the transferred lineage only, never the whole ROOT file.
use super::*;
use crate::config::IngestPilotConfig;
use crate::store::{
    Datum, PilotRetire, ownership_admission as admission, ownership_enroll_pilot::pilot_backend,
    ownership_inventory as inventory, ownership_latch as latch, set_cutover::routed_witness,
};
use crate::types::{Op, Value};
use serde_json::{Value as Json, json};

fn read(path: &Path) -> Result<Journal> {
    match ownership_journal::read(path) {
        JournalState::Known(j) => Ok(*j),
        JournalState::Unknown(e) => Err(refused(format!("successor journal UNKNOWN: {e}"))),
    }
}

fn source_binding(
    config: &IngestPilotConfig,
    req: &PilotRetire<'_>,
    lock: &OwnerLock,
    source: &Authority,
) -> Result<()> {
    admission::owner_only_regular(&config.inventory, "inventory", 0o022)?;
    let inv = inventory::read(&config.inventory).map_err(refused)?;
    let (_, db) = database(req.owner_db)?;
    let admission::MarkerRead::Known(marker) = admission::read_marker(&lock.reader().conn)? else {
        return Err(refused("missing source marker"));
    };
    if inventory::decide(inventory::Marker::Known(&marker), Some(&inv), &db)
        != inventory::Decision::NeedsJournalAndWitness
        || !inv.records.iter().any(|e| {
            e.database == db
                && e.store_id == source.store_id
                && e.unit == source.unit
                && e.enrolled_at_generation == 0
                && e.witness == config.profile
                && Path::new(&e.journal) == req.journal
        })
        || source.generation != 0
        || source.policy != config.installed_policy
    {
        return Err(refused("retired source enrollment mismatch"));
    }
    Ok(())
}

fn head(w: &ObjectWitness<impl Objects>, id: &str) -> Result<WitnessHead> {
    match w.head_evidence(id, 0) {
        Reply::Ok((h, versions)) if !versions.is_empty() => Ok(h),
        _ => Err(unknown("successor lineage")),
    }
}

fn transition(
    path: &Path,
    cert: &Certificate,
    w: &ObjectWitness<impl Objects>,
    execute: bool,
    write: bool,
) -> Result<Authority> {
    let source = &cert.request.source;
    let remote = head(w, &source.store_id)?;
    let local = if path.try_exists().map_err(refused)? {
        Some(read(path)?)
    } else {
        None
    };
    let epoch = match &local {
        Some(Journal::Active { authority }) => authority.epoch.clone(),
        Some(Journal::Pending {
            certificate,
            successor,
        }) if certificate == cert => successor.epoch.clone(),
        None => {
            let mut random = [0; 32];
            ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut random)
                .map_err(|_| refused("no fresh ownership epoch"))?;
            format!("ownership-{}", hex::encode(random))
        }
        _ => return Err(refused("unexpected successor journal")),
    };
    let successor = cert
        .successor(&epoch)
        .map_err(|_| refused("invalid successor"))?;
    let pending = Journal::Pending {
        certificate: cert.clone(),
        successor: successor.clone(),
    };
    let active = Journal::Active {
        authority: successor.clone(),
    };
    let activated = WitnessHead::Active {
        authority: successor.clone(),
    };
    let retired = WitnessHead::Retired {
        certificate: cert.clone(),
    };
    match &local {
        Some(j) if *j == active && remote == activated => return Ok(successor),
        _ if write => return Err(refused("write requires matching ACTIVE successor evidence")),
        Some(j) if *j == pending && (remote == retired || remote == activated) => {}
        None if remote == retired => {}
        _ => return Err(refused("successor journal and witness disagree")),
    }
    if execute {
        if remote == retired {
            w.keeps_first_record().map_err(refused)?;
        }
        if local.is_none() {
            ownership_journal::prepare_successor(path, cert.clone(), successor.clone())?;
        }
        if read(path)? != pending {
            return Err(refused("pending successor changed"));
        }
        if remote == retired {
            match w.activate(&successor) {
                Reply::Ok(()) => {}
                Reply::Conflict => return Err(refused("activation conflict")),
                Reply::Unknown => return Err(unknown("activate")),
            }
        }
        if head(w, &source.store_id)? != activated {
            return Err(refused("activation readback mismatch"));
        }
        ownership_journal::advance(path, &pending, &active)?;
        ownership_journal::admits(path, &successor)?;
    }
    Ok(successor)
}

impl PilotRetire<'_> {
    /// Activate a retired set, or submit one string assertion to its writer.
    /// A write supplies the entire expected authority, member, existing subject
    /// and predicate IRIs, and literal. No term creation precedes the fence.
    pub fn successor(
        &self,
        config: &IngestPilotConfig,
        legacy: &IngestPilotConfig,
        evidence: SetRetirement<'_>,
        write: Option<(&Authority, &str, &str, &str, &str)>,
    ) -> Result<Json> {
        let backend = pilot_backend(config)?;
        let (_, db) = database(self.legacy_db)?;
        let req = RetireRequest {
            journal_path: self.journal,
            owner_db: self.owner_db,
            current: self.current,
            next: self.next,
            graph_set: Some(evidence),
            profile: &config.profile,
            operator: self.operator,
            destination: legacy_root_placement(self.root_principal, &db),
            legacy_db: self.legacy_db,
            witness_profile: &config.profile,
            objects: &backend,
        };
        let _source_guard = latch::shared(self.journal)?;
        let (journal, plan, owner) = preflight(&req)?;
        let Journal::Retired { certificate } = journal else {
            return Err(refused("source must be RETIRED"));
        };
        if certificate.cut != plan.cut {
            return Err(refused("retirement cut changed"));
        }
        let source = &certificate.request.source;
        source_binding(config, self, &owner, source)?;
        let route = self
            .next
            .legacy_participant()
            .ok_or_else(|| refused("missing ROOT"))?;
        let witness = routed_witness(legacy, route)?;
        let startup = admission::EnrolledStartup {
            inventory: &legacy.inventory,
            witness: &witness,
        };
        let (root, _root_guard) = admission::preview(self.legacy_db, &startup)?;
        if root.owner.principal != self.root_principal
            || root.owner.native != native_digest(&db)
            || root.store_id == source.store_id
            || root.policy != source.policy
        {
            return Err(refused(
                "legacy enrollment differs from retirement destination",
            ));
        }
        let path = latch::sibling(self.journal, ".successor")?;
        let w = ObjectWitness::attach(source.store_id.clone(), &backend);
        let destination = lock_owner_file(&db.path)?;
        if database(self.legacy_db)?.1 != db {
            return Err(refused("destination changed"));
        }
        if !matches!(ownership_journal::read(&path), JournalState::Known(j) if matches!(*j, Journal::Active { .. }))
        {
            for graph in &plan.reversed_graphs {
                if destination.member_current_digest(graph)?
                    != owner.member_current_digest(graph)?
                {
                    return Err(refused(format!("destination member changed: {graph}")));
                }
            }
        }
        let authority = transition(&path, &certificate, &w, self.execute, write.is_some())?;
        let mut report =
            json!({"authority":authority,"members":plan.reversed_graphs,"signed":false});
        if self.execute {
            report["journal_state"] = json!("ACTIVE");
            report["witness_state"] = json!("ACTIVE");
        }
        if let Some((expected, graph, subject, predicate, value)) = write {
            let _pin = latch::shared(&path)?;
            ownership_journal::admits(&path, expected)?;
            if expected != &authority || !plan.reversed_graphs.iter().any(|g| g == graph) {
                return Err(refused("write outside successor authority"));
            }
            let term = |iri| {
                destination
                    .reader()
                    .lookup(iri)?
                    .ok_or_else(|| refused("unknown term"))
            };
            let (g, entity, attribute) = (term(graph)?, term(subject)?, term(predicate)?);
            if self.execute {
                drop(destination);
                let mut store = Store::open_enrolled(&db.path, &startup)?;
                if database(self.legacy_db)?.1 != db
                    || store.store_id()? != route.store_id
                    || store.log_epoch()? != route.log_epoch
                {
                    return Err(refused("legacy file changed before write"));
                }
                let ts = crate::time::now_iso();
                let datum = Datum {
                    entity,
                    attribute,
                    value: Value::Str(value.into()),
                    valid_from: ts.clone(),
                    valid_to: None,
                    op: Op::Assert,
                };
                ownership_journal::admits(&path, expected)?;
                let tx = store.ownership_operation(|store| {
                    if store.committed_graph_id(graph)? != Some(g)
                        || store.lookup(subject)? != Some(entity)
                        || store.lookup(predicate)? != Some(attribute)
                    {
                        return Err(refused("member or dictionary changed before write"));
                    }
                    store.transact_to_graph(&[datum], &ts, Some(self.root_principal), None, g)
                })?;
                report["transaction"] = json!(tx);
            }
        }
        Ok(report)
    }
}
