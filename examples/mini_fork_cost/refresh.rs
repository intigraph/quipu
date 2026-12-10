//! Optional 200-item status burst on the caller's disposable home copy.
use super::*;
use quipu::{
    store::Datum,
    types::{Op, Value},
};

const AT: &str = "2026-12-10T00:00:00Z";

pub(super) fn seed(home: &mut Store, graph: &str) -> quipu::Result<()> {
    write(home, graph, false)
}

fn write(home: &mut Store, graph: &str, edit: bool) -> quipu::Result<()> {
    let g = if graph == ROOT_GRAPH_IRI {
        0
    } else {
        home.committed_graph_id(graph)?
            .ok_or_else(|| quipu::Error::InvalidValue("benchmark graph absent".into()))?
    };
    let a = home.intern("urn:mini-refresh-benchmark:status")?;
    for i in 0..200 {
        let entity = home.intern(&format!("urn:mini-refresh-benchmark:item:{i}"))?;
        let row = |value: &str, op| Datum {
            entity,
            attribute: a,
            value: Value::Str(value.into()),
            valid_from: AT.into(),
            valid_to: None,
            op,
        };
        let data = if edit {
            vec![row("open", Op::Retract), row("in-progress", Op::Assert)]
        } else {
            vec![row("open", Op::Assert)]
        };
        home.ownership_operation(|s| {
            s.transact_graph_batches_tx(&[(g, data)], AT, None, Some("mini-refresh-benchmark"))
        })?;
    }
    Ok(())
}

pub(super) fn measure(
    home: &mut Store,
    catalog: &GraphSetCatalog,
    path: &std::path::Path,
    name: &str,
    graph: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    write(home, graph, true)?;
    let started = Instant::now();
    let receipt = quipu::store::graph_owner::mini_fork::refresh::refresh_on_legacy(
        catalog, home, path, name, AT,
    )?;
    let seconds = started.elapsed().as_secs_f64();
    let mini = quipu::store::graph_owner::mini_fork::local::MiniQuipu::open_recorded(path)?;
    let journal = |store: &Store| {
        member_journal_with_budget(store, store.latest_tx_id().unwrap(), graph, BUDGET)
    };
    assert_eq!(
        base_digest(&[journal(home)?])?,
        base_digest(&[journal(mini.store())?])?
    );
    println!(
        "{}",
        serde_json::json!({"refresh_s":seconds,"rows_applied":receipt.rows_applied,"item_edits":200,"equivalent":true})
    );
    Ok(())
}
