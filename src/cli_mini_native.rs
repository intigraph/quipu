//! Lifecycle calls and authorized read-back, without a second merge algorithm.
use super::{
    Failure,
    args::Args,
    config::{Configuration, route},
    wire,
};
use quipu::{
    Store,
    graph_catalog::GraphSetCatalog,
    store::graph_owner::{
        GraphSetOwner,
        mini_fork::{
            self, MemberRole, MiniForkEntry, MiniForkMember,
            local::{self, MaterializeSpec, MiniQuipu, StoreCursor},
            merge::{self, MergeBack, MergeMode, MergeRequest},
            retire::{self, RetireReason, RetireRequest},
        },
    },
};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

enum Home {
    Legacy(Box<Store>),
    Routed(Box<GraphSetOwner>),
}

impl Home {
    fn open(
        c: &Configuration,
        catalog: Arc<GraphSetCatalog>,
        write: bool,
    ) -> Result<Self, Failure> {
        if c.kind == "enrolled" {
            return c
                .enrolled_owner(catalog)
                .map(|owner| Self::Routed(Box::new(owner)));
        }
        let pin = route(&catalog, &c.graph)?;
        let path = c.root.join(format!("{}.db", pin.file_id));
        if !std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_file()) {
            return Err(Failure::new(74, "home-unavailable"));
        }
        let path = path.to_str().ok_or_else(Failure::configuration)?;
        let mut home = Store::open_cold_read_only(Path::new(path)).map_err(Failure::native)?;
        home.require_ownership().map_err(Failure::native)?;
        if home.store_id().map_err(Failure::native)? != pin.store_id
            || home.log_epoch().map_err(Failure::native)? != pin.log_epoch
        {
            return Err(Failure::new(30, "wrong-owner"));
        }
        if write {
            drop(home);
            home = Store::open(path).map_err(Failure::native)?;
            home.require_ownership().map_err(Failure::native)?;
            if home.store_id().map_err(Failure::native)? != pin.store_id
                || home.log_epoch().map_err(Failure::native)? != pin.log_epoch
            {
                return Err(Failure::new(75, "home-changed-during-open"));
            }
        }
        c.configure(&mut home).map_err(Failure::native)?;
        Ok(Self::Legacy(Box::new(home)))
    }

    fn read<T>(
        &self,
        c: &Configuration,
        f: impl FnOnce(&Store) -> quipu::Result<T>,
    ) -> Result<T, Failure> {
        match self {
            Self::Legacy(store) => f(store).map_err(Failure::native),
            Self::Routed(owner) => owner
                .read_members(
                    &BTreeSet::from([c.graph.clone()]),
                    Instant::now() + Duration::from_secs(5),
                    |reads| f(reads[0].store),
                )
                .map_err(Failure::native),
        }
    }
    fn entry(&self, c: &Configuration, name: &str) -> Result<MiniForkEntry, Failure> {
        let entry = self
            .read(c, |home| mini_fork::mini_fork_entry(home, name))?
            .ok_or_else(|| Failure::new(31, "not-registered"))?;
        let catalog = c.catalog()?;
        let pin = route(&catalog, &c.graph)?;
        if entry.base.store_id != pin.store_id || entry.base.log_epoch != pin.log_epoch {
            return Err(Failure::new(30, "wrong-owner"));
        }
        Ok(entry)
    }
}

fn observe(
    home: &Home,
    c: &Configuration,
    a: &Args,
    path: Option<&Path>,
    out: &mut Value,
) -> Result<MiniForkEntry, Failure> {
    let entry = home.entry(c, &a.name)?;
    let retirement = home.read(c, |home| retire::retirement(home, &a.name))?;
    out["state"]["registry"] = json!(if retirement.is_some() {
        "retired"
    } else {
        "open"
    });
    if let Some(r) = retirement {
        if r.last_merge == "promoted" {
            let promotion = home
                .read(c, |home| retire::promotion::receipt(home, &a.name))?
                .ok_or_else(|| Failure::new(75, "promotion-readback-unknown"))?;
            out["promotion"] = json!(promotion);
        }
        out["retirement"] = json!({"name":r.name,"store_id":r.store_id,
            "last_merge":r.last_merge,"fenced_head":r.fenced_head});
    }
    let mini = path
        .map(|path| MiniQuipu::open_read_only(path, &entry))
        .transpose()
        .map_err(Failure::native)?;
    let head = mini
        .as_ref()
        .map(MiniQuipu::head)
        .transpose()
        .map_err(Failure::native)?;
    if let Some(mini) = &mini {
        out["state"]["mini_fenced"] = json!(
            retire::fenced(mini.store())
                .map_err(Failure::native)?
                .is_some()
        );
    }
    out["descriptor"] = wire::descriptor(&a.owner, &entry, head.as_ref());
    out["mini_head"] = out["descriptor"]["mini_head"].clone();
    out["remainder"] = json!(entry.last_merge);
    Ok(entry)
}

pub(super) fn execute(a: &Args, c: &Configuration, out: &mut Value) -> Result<i32, Failure> {
    // Catalog configuration alone cannot convert an existing standalone proposal.
    if a.verb != "list"
        && let Ok(mini) =
            quipu::store::graph_owner::mini_fork::local::unbound::UnboundMini::open_read_only(
                &c.mini_directory.join(&a.file),
                &a.owner,
                &a.name,
            )
    {
        // Only inspect or abandon the existing proposal. Its recorded members
        // cannot authorize a new registration under a catalog binding.
        if matches!(a.verb.as_str(), "register" | "materialize") {
            return Err(Failure::new(47, "catalog-unbound"));
        }
        let (graph, additional) = mini
            .entry()
            .writable
            .split_first()
            .ok_or_else(Failure::configuration)?;
        return super::unbound::execute(
            a,
            &super::config::UnboundConfiguration {
                graph: graph.clone(),
                additional_writable: additional.to_vec(),
                mini_directory: c.mini_directory.clone(),
            },
            out,
        );
    }
    if ["bind", "promote", "release"].contains(&a.verb.as_str()) {
        return Err(Failure::new(64, "unsupported-mini-operation"));
    }
    let decisions = decision_file(a)?;
    c.validate()?;
    let catalog = c.catalog()?;
    let path = c.mini_directory.join(&a.file);
    if ["register", "materialize"].contains(&a.verb.as_str()) {
        return create(a, c, &catalog, out);
    }
    let read = Home::open(c, catalog.clone(), false)?;
    if a.verb == "list" {
        let pin = route(&catalog, &c.graph)?;
        out["listing"] = serde_json::to_value(read.read(c, |home| {
            mini_fork::recovery::list(home, &pin.store_id, &pin.log_epoch)
        })?)
        .map_err(|_| Failure::new(75, "listing-serialization-unknown"))?;
        out["owner"] = json!(a.owner);
        out["outcome"] = json!("OK");
        return Ok(0);
    }
    if ["recover", "hold"].contains(&a.verb.as_str()) {
        drop(read);
        let pin = route(&catalog, &c.graph)?;
        let mut home = Home::open(c, catalog.clone(), true)?;
        let operation = |store: &mut Store| -> quipu::Result<Value> {
            if a.verb == "hold" {
                mini_fork::recovery::hold(
                    store,
                    &pin.store_id,
                    &pin.log_epoch,
                    &a.name,
                    a.get("--lease-token").unwrap_or(""),
                )?;
                Ok(json!({"schema":"quipu-mini-recovery-hold/v1", "name":a.name}))
            } else {
                let seconds = a
                    .get("--lease-seconds")
                    .unwrap_or("300")
                    .parse::<u32>()
                    .map_err(|_| quipu::Error::InvalidValue("invalid lease duration".into()))?;
                serde_json::to_value(mini_fork::recovery::acquire(
                    store,
                    &pin.store_id,
                    &pin.log_epoch,
                    &a.name,
                    c.actor.as_deref().unwrap_or(&a.owner),
                    seconds,
                )?)
                .map_err(|e| quipu::Error::Serialization(e.to_string()))
            }
        };
        out["recovery"] = match &mut home {
            Home::Legacy(store) => operation(store),
            Home::Routed(owner) => {
                if a.verb == "hold" {
                    owner
                        .hold_mini_recovery(&a.name, a.get("--lease-token").unwrap_or(""))
                        .map(|()| json!({"schema":"quipu-mini-recovery-hold/v1", "name":a.name}))
                } else {
                    let seconds = a
                        .get("--lease-seconds")
                        .unwrap_or("300")
                        .parse()
                        .map_err(|_| Failure::argv())?;
                    owner
                        .acquire_mini_recovery(
                            &a.name,
                            c.actor.as_deref().unwrap_or(&a.owner),
                            seconds,
                        )
                        .and_then(|lease| {
                            serde_json::to_value(lease)
                                .map_err(|e| quipu::Error::Serialization(e.to_string()))
                        })
                }
            }
        }
        .map_err(Failure::native)?;
        out["outcome"] = json!("OK");
        return Ok(0);
    }
    if a.verb == "receipt" {
        let entry = observe(&read, c, a, None, out)?;
        let receipt = if let Some(incoming) = a.get("--incoming") {
            let (lineage, tx) = incoming.rsplit_once('#').ok_or_else(Failure::argv)?;
            let (id, epoch) = lineage.split_once('@').ok_or_else(Failure::argv)?;
            let cursor = StoreCursor {
                store_id: id.into(),
                log_epoch: epoch.into(),
                tx: tx.parse().map_err(|_| Failure::argv())?,
            };
            if cursor.store_id != entry.store_id || cursor.log_epoch != entry.log_epoch {
                return Err(Failure::new(27, "X8 foreign-cursor"));
            }
            let request = merge_request(a, c, "");
            let key = match &decisions {
                Some(file) => merge::receipt::ReceiptKey::with_decisions(&cursor, &request, file),
                None => merge::receipt::ReceiptKey::new(&cursor, &request),
            }
            .map_err(Failure::native)?;
            match &read {
                Home::Legacy(home) => merge::receipt::lookup_on_legacy(&catalog, home, &key),
                Home::Routed(owner) => owner.lookup_mini_receipt(&key),
            }
            .map_err(Failure::native)?
        } else {
            read.read(c, |home| retire::verify_receipts(home, &a.name))?
                .into_iter()
                .find(|r| Some(r.merge_id.as_str()) == a.get("--merge-id"))
        }
        .ok_or_else(|| Failure::new(75, "receipt-unknown"))?;
        if !receipt
            .incoming
            .starts_with(&format!("{}@{}#", entry.store_id, entry.log_epoch))
        {
            return Err(Failure::new(75, "receipt-identity-unverified"));
        }
        out["merge_id"] = json!(receipt.merge_id);
        out["receipt"] = json!(receipt);
        out["outcome"] = json!("OK");
        return Ok(0);
    }
    if a.verb == "refresh" {
        drop(read);
        let mut home = Home::open(c, catalog.clone(), true)?;
        let at = a.get("--timestamp").ok_or_else(Failure::argv)?;
        let receipt = match &mut home {
            Home::Legacy(store) => {
                mini_fork::refresh::refresh_on_legacy(&catalog, store, &path, &a.name, at)
            }
            Home::Routed(owner) => owner.refresh_mini_quipu(&path, &a.name, at),
        }
        .map_err(Failure::native)?;
        out["refresh"] = json!(receipt);
        observe(&home, c, a, Some(&path), out)
            .map_err(|_| Failure::new(75, "refresh-readback-unknown"))?;
        out["outcome"] = json!("OK");
        return Ok(0);
    }
    observe(&read, c, a, Some(&path), out)?;
    if a.verb == "status" {
        out["outcome"] = json!("OK");
        return Ok(0);
    }
    if a.verb == "plan" {
        let request = merge_request(a, c, a.get("--timestamp").ok_or_else(Failure::argv)?);
        let preview = match &read {
            Home::Legacy(home) => merge::preview_cold_on_legacy(&catalog, home, &path, &request),
            Home::Routed(owner) => owner.preview_mini_quipu_cold(&path, &request),
        }
        .map_err(Failure::native)?;
        out["holds"] = json!(preview.conflicts);
        out["plan"] = json!(preview);
        out["outcome"] = json!("OK");
        return Ok(0);
    }
    drop(read);
    let mut home = Home::open(c, catalog.clone(), true)?;
    let timestamp = a.get("--timestamp").ok_or_else(Failure::argv)?;
    if a.verb == "merge" {
        let request = merge_request(a, c, timestamp);
        let result = match &mut home {
            Home::Legacy(store) => match &decisions {
                Some(file) => merge::merge_cold_with_decisions_on_legacy(
                    &catalog, store, &path, &request, file,
                ),
                None => merge::merge_cold_on_legacy(&catalog, store, &path, &request),
            },
            Home::Routed(owner) => match &decisions {
                Some(file) => owner.merge_mini_quipu_cold_with_decisions(&path, &request, file),
                None => owner.merge_mini_quipu_cold(&path, &request),
            },
        }
        .map_err(Failure::native)?;
        let (receipt, already) = match result {
            MergeBack::Merged(receipt) => (receipt, false),
            MergeBack::AlreadyApplied(receipt) => (receipt, true),
            MergeBack::Conflicts(holds) => {
                out["holds"] = json!(holds);
                out["outcome"] = json!("HELD");
                return Ok(38);
            }
            #[cfg(feature = "shacl")]
            MergeBack::Refused(_) => return Err(Failure::new(39, "current-home-shape-refusal")),
        };
        out["merge_id"] = json!(receipt.merge_id);
        out["receipt"] = json!(receipt);
        observe(&home, c, a, Some(&path), out)
            .map_err(|_| Failure::new(75, "merge-readback-unknown"))?;
        out["outcome"] = json!(if already { "ALREADY_APPLIED" } else { "OK" });
    } else {
        let result = if a.get("--reason") == Some("promoted") {
            #[cfg(not(feature = "remote"))]
            return Err(Failure::new(64, "unsupported-mini-operation"));
            #[cfg(feature = "remote")]
            {
                let confirmed = super::promote::confirm(a, c)?;
                match &mut home {
                    Home::Legacy(store) => retire::promotion::retire_cold_on_legacy(
                        store, &path, &a.name, timestamp, &confirmed,
                    ),
                    Home::Routed(owner) => {
                        owner.retire_promoted_mini(&path, &a.name, timestamp, &confirmed)
                    }
                }
            }
        } else {
            let request = RetireRequest {
                name: &a.name,
                reason: if a.get("--reason") == Some("final-merge") {
                    RetireReason::FinalMerge
                } else {
                    RetireReason::Abandoned
                },
                timestamp,
            };
            match &mut home {
                Home::Legacy(store) => retire::retire_cold_on_legacy(store, &path, &request),
                Home::Routed(owner) => owner.retire_mini_quipu_cold(&path, &request),
            }
        };
        // The mini fence can commit before home closure: retain separately
        // observed state even when completion or verification is UNKNOWN.
        let observed = observe(&home, c, a, Some(&path), out);
        result.map_err(Failure::native)?;
        observed.map_err(|_| Failure::new(75, "retire-readback-unknown"))?;
        out["receipts"] = json!(
            home.read(c, |s| retire::verify_receipts(s, &a.name))
                .map_err(|_| Failure::new(75, "retire-receipts-unknown"))?
        );
        out["outcome"] = json!("OK");
    }
    Ok(0)
}

fn merge_request<'a>(a: &'a Args, c: &'a Configuration, timestamp: &'a str) -> MergeRequest<'a> {
    MergeRequest {
        name: &a.name,
        mode: match a.get("--mode") {
            Some("partial-entity") => MergeMode::PartialEntity,
            Some("partial-slot") => MergeMode::PartialSlot,
            _ => MergeMode::Atomic,
        },
        decided: None,
        timestamp,
        actor: c.actor.as_deref(),
    }
}

fn create(
    a: &Args,
    c: &Configuration,
    catalog: &Arc<GraphSetCatalog>,
    out: &mut Value,
) -> Result<i32, Failure> {
    let selected = route(catalog, &c.graph)?;
    let members = [
        ("--writable", MemberRole::Writable),
        ("--reference", MemberRole::Reference),
    ]
    .into_iter()
    .flat_map(|(flag, role)| {
        a.values
            .get(flag)
            .into_iter()
            .flatten()
            .map(move |iri| MiniForkMember {
                iri: iri.clone(),
                role,
            })
    })
    .collect::<Vec<_>>();
    for member in members.iter().filter(|m| m.role == MemberRole::Reference) {
        if route(catalog, &member.iri)?.store_id != selected.store_id {
            return Err(Failure::new(66, "unsupported-cross-owner-reference"));
        }
    }
    let spec = MaterializeSpec {
        base_row_budget: a
            .get("--base-row-budget")
            .map(|v| v.parse().map_err(|_| Failure::argv()))
            .transpose()?
            .unwrap_or(c.base_row_budget),
        name: a.name.clone(),
        members,
        created_at: a.get("--timestamp").ok_or_else(Failure::argv)?.to_owned(),
    };
    let mut home = Home::open(c, catalog.clone(), true)?;
    let mini = match &mut home {
        Home::Legacy(store) => {
            local::materialize_confined_on_legacy(catalog, store, &spec, &c.mini_directory, &a.file)
        }
        Home::Routed(owner) => {
            owner.materialize_mini_quipu_confined(&spec, &c.mini_directory, &a.file)
        }
    }
    .map_err(Failure::native)?;
    *out = wire::descriptor(
        &a.owner,
        mini.entry(),
        Some(
            &mini
                .head()
                .map_err(|_| Failure::new(75, "creation-head-unknown"))?,
        ),
    );
    Ok(0)
}

fn decision_file(a: &Args) -> Result<Option<merge::decisions::DecisionFile>, Failure> {
    use std::io::Read;
    let Some(path) = a.get("--decisions") else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(|_| Failure::new(37, "invalid-decision-file"))?
        .take(1_048_577)
        .read_to_end(&mut bytes)
        .map_err(|_| Failure::new(37, "invalid-decision-file"))?;
    if bytes.len() > 1_048_576 {
        return Err(Failure::new(37, "invalid-decision-file"));
    }
    let file: merge::decisions::DecisionFile =
        serde_json::from_slice(&bytes).map_err(|_| Failure::new(37, "invalid-decision-file"))?;
    file.digest().map_err(Failure::native)?;
    Ok(Some(file))
}
