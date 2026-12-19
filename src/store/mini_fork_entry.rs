//! Registry preparation under the home transaction.
use super::*;

pub(super) fn prepare_entry(
    store: &Store,
    plan: &Plan<'_>,
    request: &MiniForkRequest,
    cache: &JournalCache,
) -> Result<MiniForkEntry> {
    let home = store.store_id()?;
    if is_mini_quipu(store)?
        || (has_table(store, "mini_quipu_forks")?
            && store
                .conn
                .prepare("SELECT 1 FROM mini_quipu_forks WHERE store_id = ?1")?
                .exists([&home])?)
    {
        return Err(refused(
            MiniForkRefusal::X5NestedFork,
            "the home owner is itself a mini-Quipu; a base is always a home cut",
        ));
    }
    if home != plan.owner.store_id || store.log_epoch()? != plan.owner.log_epoch {
        return Err(classified(
            crate::mini_quipu_refusal::Refusal::WrongOwner,
            "home owner identity or epoch differs from the catalog",
        ));
    }
    if request.store_id == home {
        return Err(refused(
            MiniForkRefusal::X1RoutedWriter,
            "the mini-Quipu identity is the home owner itself",
        ));
    }
    if has_table(store, "mini_quipu_forks")?
        && store
            .conn
            .prepare("SELECT 1 FROM mini_quipu_forks WHERE name = ?1 OR store_id = ?2")?
            .exists([&request.name, &request.store_id])?
    {
        return Err(classified(
            crate::mini_quipu_refusal::Refusal::DestinationExists,
            "fork name or mini-Quipu identity is already registered",
        ));
    }
    let cut = store.latest_tx_id()?;
    // Reference members are read-through: the mini copies none of their
    // rows, so no row budget applies and none is read here. A reference this
    // owner holds must still exist. Cross-owner reference admission remains
    // with its existing seam.
    for reference in &plan.references {
        if reference.owner_store_id == home
            && reference.iri != ROOT_GRAPH_IRI
            && store.committed_graph_id(&reference.iri)?.is_none()
        {
            return Err(invalid(
                crate::mini_quipu_refusal::InputCause::HomeMemberAbsent,
            ));
        }
    }
    let journals = plan
        .writable
        .iter()
        .map(|graph| cache.journal(store, cut, graph, request.base_row_budget))
        .collect::<Result<Vec<_>>>()?;
    let entry = MiniForkEntry {
        name: request.name.clone(),
        base_row_budget: request.base_row_budget,
        store_id: request.store_id.clone(),
        log_epoch: request.log_epoch.clone(),
        base: BaseCut {
            store_id: home,
            log_epoch: plan.owner.log_epoch.clone(),
            local_tx: cut,
            catalog_revision: plan.revision,
            owner_generation: plan.owner.generation,
            policy_revision: plan.owner.policy.clone(),
        },
        writable: plan.writable.clone(),
        references: plan.references.clone(),
        shapes_hash: shapes_hash(store, cut)?,
        base_digest: base_digest(&journals)?,
        created_at: request.created_at.clone(),
        merged_head: None,
        last_merge: None,
    };
    Ok(entry)
}
