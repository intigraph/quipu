//! Wall time of a mini-Quipu fork on a copy of a real home.
//!
//!     cargo run --release --example mini_fork_cost -- HOME.db OUT_DIR RUNS \
//!         w:GRAPH... r:GRAPH...
//!
//! WRITES to `HOME.db` (it adopts the file, and every materialization records a
//! registry entry and term-space reservation), so run it only on a disposable
//! copy. Each run materializes a fresh mini into `OUT_DIR` under its own fork
//! name and times what it can observe from outside: the home active-state read
//! of every member, the whole materialization, and a second verification read
//! of the writable members on the new file. Prints one JSON line per run.
//! `MINI_COST_REFRESH=1` seeds 200 fictional item statuses before each fork,
//! edits each once afterwards and reports refresh wall time and equivalence.
//! `MINI_COST_SKIP_READ=1` skips the separate home read, which would otherwise
//! warm the page cache for the fork; `MINI_COST_KEEP=1` keeps each mini file.

use quipu::Store;
use quipu::graph_catalog::{Budget, GraphSetCatalog, Route};
use quipu::schema::ROOT_GRAPH_IRI;
use quipu::store::graph_owner::mini_fork::{
    MemberRole, MiniForkMember, base_digest,
    local::{MaterializeSpec, materialize_on_legacy},
    member_journal_with_budget,
};
use std::time::Instant;

#[path = "mini_fork_cost/refresh.rs"]
mod refresh;

const BUDGET: usize = 12_000_000;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [home_path, out_dir, runs, members @ ..] = args.as_slice() else {
        return Err("usage: HOME.db OUT_DIR RUNS w:GRAPH... r:GRAPH...".into());
    };
    let members: Vec<MiniForkMember> = members
        .iter()
        .map(|m| match m.split_once(':') {
            Some(("w", iri)) => Ok((iri, MemberRole::Writable)),
            Some(("r", iri)) => Ok((iri, MemberRole::Reference)),
            _ => Err(format!("member must be w:IRI or r:IRI: {m}")),
        })
        .map(|r| {
            r.map(|(iri, role)| MiniForkMember {
                iri: iri.to_owned(),
                role,
            })
        })
        .collect::<Result<_, _>>()?;
    let started = Instant::now();
    Store::adopt(home_path)?;
    let mut home = Store::open(home_path)?;
    eprintln!("open+adopt {:.2}s", started.elapsed().as_secs_f64());
    let legacy_id = home.store_id()?;
    let pin = Route {
        graph: ROOT_GRAPH_IRI.into(),
        file_id: "legacy".into(),
        store_id: legacy_id.clone(),
        log_epoch: home.log_epoch()?,
        generation: 1,
        policy: "policy-v1".into(),
    };
    let mut legacy_graphs = vec![ROOT_GRAPH_IRI.to_owned()];
    legacy_graphs.extend(members.iter().map(|m| m.iri.clone()));
    let budget = Budget {
        max_owners: 1,
        queued_per_owner: 1,
        readers_per_owner: 1,
        max_queued: 1,
        max_connections: 8,
    };
    let catalog = GraphSetCatalog::new(1, &legacy_id, vec![], budget, 4096)?
        .with_legacy_graphs(pin, legacy_graphs)?;
    for run in 0..runs.parse::<usize>()? {
        let refresh_graph = members
            .iter()
            .find(|m| m.role == MemberRole::Writable)
            .ok_or("no writable member")?
            .iri
            .clone();
        let measure_refresh = std::env::var_os("MINI_COST_REFRESH").is_some();
        if measure_refresh {
            refresh::seed(&mut home, &refresh_graph)?;
        }
        let cut = home.latest_tx_id()?;
        let started = Instant::now();
        let mut active_rows = 0;
        for m in members
            .iter()
            .filter(|_| std::env::var_os("MINI_COST_SKIP_READ").is_none())
        {
            let one = Instant::now();
            let rows = member_journal_with_budget(&home, cut, &m.iri, BUDGET)?
                .rows()
                .len();
            eprintln!(
                "  {} rows={rows} {:.2}s",
                m.iri,
                one.elapsed().as_secs_f64()
            );
            active_rows += rows;
        }
        let home_read = started.elapsed().as_secs_f64();
        let name = format!("cost-{}-{run}", std::process::id());
        let path = std::path::Path::new(out_dir).join(format!("{name}.db"));
        let spec = MaterializeSpec {
            name: name.clone(),
            members: members.clone(),
            created_at: "2026-12-08T00:00:00Z".into(),
            base_row_budget: BUDGET,
        };
        let started = Instant::now();
        let mini = materialize_on_legacy(&catalog, &mut home, &spec, &path)?;
        let fork = started.elapsed().as_secs_f64();
        let started = Instant::now();
        let head = mini.store().latest_tx_id()?;
        let journals = mini
            .entry()
            .writable
            .iter()
            .map(|g| member_journal_with_budget(mini.store(), head, g, BUDGET))
            .collect::<quipu::Result<Vec<_>>>()?;
        base_digest(&journals)?;
        let verify = started.elapsed().as_secs_f64();
        drop(mini);
        if measure_refresh {
            refresh::measure(&mut home, &catalog, &path, &name, &refresh_graph)?;
        }
        let mini_bytes = std::fs::metadata(&path)?.len();
        println!(
            "{{\"run\":{run},\"fork_s\":{fork:.2},\"home_active_read_s\":{home_read:.2},\
             \"verify_read_s\":{verify:.2},\"active_rows\":{active_rows},\
             \"mini_bytes\":{mini_bytes}}}"
        );
        if std::env::var_os("MINI_COST_KEEP").is_none() {
            std::fs::remove_file(&path)?;
        }
    }
    Ok(())
}
