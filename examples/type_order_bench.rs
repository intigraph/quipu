//! Cost of a type test beside a pattern that covers part of the class.
//!
//!     cargo run --release --example type_order_bench -- [NODES] [RUNS]
//!
//! For 1, 50 and 100 percent of NODES (default 3,000) typed nodes, the fixture
//! gives that share a `trackedBy` edge and times
//! `?d a ex:Directive ; ex:trackedBy ?t`. Half of the nodes have a subclass.
//! The last line times a repository found by name and then its activities.
//! Prints one tab-separated line per case: name, rows, median milliseconds. No
//! assertions: it reports numbers. `scripts/bench-type-order.sh` runs it on
//! several revisions and prints one table.

use std::fmt::Write as _;
use std::time::Instant;

use oxrdfio::RdfFormat;
use quipu::Store;
use quipu::sparql::query;

const PREFIXES: &str = "@prefix ex: <http://example.org/> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n";

fn load(ttl: &str) -> quipu::Result<Store> {
    let mut store = Store::open_in_memory()?;
    let at = "2026-01-01T00:00:00Z";
    let body = format!("{PREFIXES}{ttl}");
    quipu::rdf::ingest_rdf(
        &mut store,
        body.as_bytes(),
        RdfFormat::Turtle,
        None,
        at,
        None,
        None,
    )?;
    Ok(store)
}

fn directives(nodes: usize, percent: usize) -> String {
    let mut ttl = String::from("ex:Rule rdfs:subClassOf ex:Directive .\n");
    for i in 0..nodes {
        let class = ["Directive", "Rule"][i % 2];
        let _ = writeln!(ttl, "ex:d{i} a ex:{class} .");
        if i < nodes * percent / 100 {
            let _ = writeln!(ttl, "ex:d{i} ex:trackedBy ex:item{i} .");
        }
    }
    ttl
}

fn activities(nodes: usize) -> String {
    let mut ttl = String::from("ex:r0 ex:name \"r0\" . ex:r1 ex:name \"r1\" .\n");
    for i in 0..nodes {
        // Forty activities belong to the repository the query names.
        let repo = usize::from(i >= 40);
        let _ = writeln!(ttl, "ex:a{i} a ex:Activity ; ex:inRepo ex:r{repo} .");
    }
    ttl
}

fn report(name: &str, store: &Store, body: &str, runs: usize) -> quipu::Result<()> {
    let text = format!("PREFIX ex: <http://example.org/> SELECT * WHERE {{ {body} }}");
    // One run fills the term and statement caches.
    let rows = query(store, &text)?.rows().len();
    let mut times = Vec::with_capacity(runs);
    for _ in 0..runs {
        let started = Instant::now();
        query(store, &text)?;
        times.push(started.elapsed().as_secs_f64() * 1000.0);
    }
    times.sort_by(f64::total_cmp);
    println!("{name}\t{rows}\t{:.2}", times[times.len() / 2]);
    Ok(())
}

fn main() -> quipu::Result<()> {
    let mut args = std::env::args().skip(1);
    let mut number = |default: usize| {
        args.next()
            .map_or(default, |arg| arg.parse().expect("a whole number"))
    };
    let nodes = number(3_000);
    let runs = number(21).max(1);
    for percent in [1, 50, 100] {
        let store = load(&directives(nodes, percent))?;
        let body = "?d a ex:Directive ; ex:trackedBy ?t";
        report(&format!("tracked {percent}%"), &store, body, runs)?;
    }
    let store = load(&activities(nodes))?;
    let body = "?repo ex:name \"r0\" . ?a a ex:Activity . ?a ex:inRepo ?repo";
    report("repository by name", &store, body, runs)
}
