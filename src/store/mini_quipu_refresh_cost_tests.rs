//! Explicitly ignored production-size experiment. Supply only a disposable
//! home copy and a writable graph; the source database is never selected here.
use super::super::{
    MemberRole, MiniForkMember,
    local::{MaterializeSpec, materialize_on_legacy},
};
use super::*;
use crate::{
    graph_catalog::{Budget, GraphSetCatalog, Route},
    schema::ROOT_GRAPH_IRI,
    store::Datum,
    types::{Op, Value},
};
use std::time::Instant;

fn burst(home: &mut Store, graph: &str, namespace: &str, edit: bool) -> Result<()> {
    let g = if graph == ROOT_GRAPH_IRI {
        0
    } else {
        home.committed_graph_id(graph)?
            .ok_or_else(|| Error::InvalidValue("benchmark member absent".into()))?
    };
    let a = home.intern("urn:refresh-cost:status")?;
    for i in 0..200 {
        let entity = home.intern(&format!("urn:refresh-cost:{namespace}:item:{i}"))?;
        let row = |text: &str, op| Datum {
            entity,
            attribute: a,
            value: Value::Str(text.into()),
            valid_from: "2026-01-01T00:00:00Z".into(),
            valid_to: None,
            op,
        };
        let data = if edit {
            vec![row("open", Op::Retract), row("in-progress", Op::Assert)]
        } else {
            vec![row("open", Op::Assert)]
        };
        home.ownership_operation(|s| {
            s.transact_graph_batches_tx(
                &[(g, data)],
                "2026-01-01T00:00:00Z",
                None,
                Some("refresh-cost"),
            )
        })?;
    }
    Ok(())
}

#[test]
#[ignore = "requires an explicitly supplied disposable production-size copy"]
fn refresh_production_copy_cost() {
    let path = std::env::var("QUIPU_REFRESH_COST_HOME").expect("supply disposable HOME copy");
    let graph = std::env::var("QUIPU_REFRESH_COST_GRAPH").expect("supply exact writable graph");
    let parent = Path::new(&path).parent().unwrap();
    let dir = tempfile::Builder::new()
        .prefix("refresh-cost-")
        .tempdir_in(parent)
        .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    Store::adopt(&path).unwrap();
    let mut home = Store::open(&path).unwrap();
    let id = home.store_id().unwrap();
    let route = Route {
        graph: ROOT_GRAPH_IRI.into(),
        file_id: "home".into(),
        store_id: id.clone(),
        log_epoch: home.log_epoch().unwrap(),
        generation: 1,
        policy: "benchmark".into(),
    };
    let catalog = GraphSetCatalog::new(
        1,
        &id,
        vec![],
        Budget {
            max_owners: 1,
            queued_per_owner: 1,
            readers_per_owner: 1,
            max_queued: 1,
            max_connections: 8,
        },
        4096,
    )
    .unwrap()
    .with_legacy_graphs(
        route,
        if graph == ROOT_GRAPH_IRI {
            vec![graph.clone()]
        } else {
            vec![ROOT_GRAPH_IRI.into(), graph.clone()]
        },
    )
    .unwrap();
    let name = dir.path().file_name().unwrap().to_str().unwrap().to_owned();
    burst(&mut home, &graph, &name, false).unwrap();
    let mini_path = dir.path().join("mini.db");
    let spec = MaterializeSpec {
        name: name.clone(),
        members: vec![MiniForkMember {
            iri: graph.clone(),
            role: MemberRole::Writable,
        }],
        created_at: "2026-01-01T00:00:00Z".into(),
        base_row_budget: 12_000_000,
    };
    let start = Instant::now();
    let mini = materialize_on_legacy(&catalog, &mut home, &spec, &mini_path).unwrap();
    let fork_s = start.elapsed().as_secs_f64();
    drop(mini);
    burst(&mut home, &graph, &name, true).unwrap();
    let start = Instant::now();
    let receipt = refresh_on_legacy(
        &catalog,
        &mut home,
        &mini_path,
        &spec.name,
        "2026-02-01T00:00:00Z",
    )
    .unwrap();
    let refresh_s = start.elapsed().as_secs_f64();
    let mini = MiniQuipu::open_recorded(&mini_path).unwrap();
    let journals = |s: &Store| {
        super::super::member_journal_with_budget(s, s.latest_tx_id().unwrap(), &graph, 12_000_000)
            .unwrap()
    };
    assert_eq!(
        super::super::base_digest(&[journals(&home)]).unwrap(),
        super::super::base_digest(&[journals(mini.store())]).unwrap()
    );
    assert_eq!(receipt.rows_applied, 400);
    println!(
        "{}",
        serde_json::json!({"fork_s":fork_s,"refresh_s":refresh_s,"item_edits":200,"rows_applied":receipt.rows_applied,"equivalent":true})
    );
    drop(mini);
    drop(home);
    dir.close().unwrap();
}
