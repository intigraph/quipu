//! Compare one fork with a 200-transaction refresh on a disposable home copy.
//!
//! Usage: `just --command cargo run --release --no-default-features --example
//! mini_refresh_cost -- COPY.db PRIVATE_OUTPUT_DIR WRITABLE_IRI [REFERENCE_IRI...]`.
//! This adopts and WRITES the supplied copy. Never supply a live home database.
use std::{path::Path, time::Instant};

use quipu::{
    Store,
    graph_catalog::{Budget, GraphSetCatalog, Route},
    schema::ROOT_GRAPH_IRI,
    store::{
        Datum,
        graph_owner::mini_fork::{
            MemberRole, MiniForkMember,
            local::{MaterializeSpec, materialize_on_legacy, refresh::refresh_on_legacy},
        },
    },
    types::{Op, Value},
};

const AT: &str = "2026-01-01T00:00:00Z";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [home_path, directory, graph, references @ ..] = args.as_slice() else {
        return Err("usage: COPY.db PRIVATE_OUTPUT_DIR WRITABLE_IRI [REFERENCE_IRI...]".into());
    };
    Store::adopt(home_path)?;
    let mut home = Store::open(home_path)?;
    let store_id = home.store_id()?;
    let catalog = GraphSetCatalog::new(
        1,
        &store_id,
        vec![],
        Budget {
            max_owners: 1,
            queued_per_owner: 1,
            readers_per_owner: 1,
            max_queued: 1,
            max_connections: 8,
        },
        4096,
    )?
    .with_legacy_graphs(
        Route {
            graph: ROOT_GRAPH_IRI.into(),
            file_id: "legacy".into(),
            store_id,
            log_epoch: home.log_epoch()?,
            generation: 1,
            policy: "benchmark".into(),
        },
        std::iter::once(ROOT_GRAPH_IRI.to_owned())
            .chain(std::iter::once(graph.clone()))
            .chain(references.iter().cloned())
            .collect(),
    )?;
    let query = format!("SELECT DISTINCT ?s FROM <{graph}> WHERE {{ ?s ?p ?o }} LIMIT 200");
    let subjects = quipu::sparql::query(&home, &query)?
        .rows()
        .iter()
        .map(|row| match row.get("s") {
            Some(Value::Ref(id)) => Ok(*id),
            _ => Err("expected an IRI subject"),
        })
        .collect::<Result<Vec<_>, _>>()?;
    if subjects.len() != 200 {
        return Err("benchmark needs at least 200 writable subjects".into());
    }
    let g = home
        .committed_graph_id(graph)?
        .ok_or("missing writable graph")?;
    let attribute = home.intern("urn:mini-refresh-benchmark:revision")?;
    let datum = |entity, value, op| Datum {
        entity,
        attribute,
        value: Value::Int(value),
        valid_from: AT.into(),
        valid_to: None,
        op,
    };
    for entity in &subjects {
        home.ownership_operation(|s| {
            s.transact_to_graph(&[datum(*entity, 0, Op::Assert)], AT, None, None, g)
        })?;
    }
    let spec = MaterializeSpec {
        name: "refresh-cost".into(),
        created_at: AT.into(),
        base_row_budget: 12_000_000,
        members: std::iter::once(MiniForkMember {
            iri: graph.clone(),
            role: MemberRole::Writable,
        })
        .chain(references.iter().map(|iri| MiniForkMember {
            iri: iri.clone(),
            role: MemberRole::Reference,
        }))
        .collect(),
    };
    let path = Path::new(directory).join("refresh-cost.db");
    let started = Instant::now();
    let mini = materialize_on_legacy(&catalog, &mut home, &spec, &path)?;
    let fork_s = started.elapsed().as_secs_f64();
    drop(mini);
    for entity in &subjects {
        home.ownership_operation(|s| {
            s.transact_to_graph(
                &[
                    datum(*entity, 0, Op::Retract),
                    datum(*entity, 1, Op::Assert),
                ],
                "2026-02-01T00:00:00Z",
                None,
                None,
                g,
            )
        })?;
    }
    let started = Instant::now();
    let receipt = refresh_on_legacy(&catalog, &mut home, &path, &spec.name)?;
    let refresh_s = started.elapsed().as_secs_f64();
    println!(
        "{}",
        serde_json::json!({"transactions":subjects.len(), "rows_applied":receipt.rows_applied,
        "fork_s":fork_s, "refresh_s":refresh_s, "mini_bytes":std::fs::metadata(&path)?.len()})
    );
    std::fs::remove_file(&path)?;
    Ok(())
}
